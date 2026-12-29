//! Human-readable rendering for Interpreter v2 / connect v3 authorization data.
//!
//! The management API returns JSON; CLI and TUI share these helpers so pattern
//! grants, wildcard delegation, tombstones, and owner fallbacks are displayed
//! consistently.
use harmion_client::{
    ApiErrorCode, Error as ClientError,
    protocol::{
        FilterSpec, GrantSpec,
        interpreter::{self, ProviderManifest},
    },
};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const NO_PERMISSION: &str = "権限なし（不可）";
pub(crate) const PROVIDE_WILDCARD_DELEGATION: &str =
    "この名前空間に将来追加・更新される Provider を追加承認なしで提供可能にする";
pub(crate) const CALL_WILDCARD_DELEGATION: &str = "この名前空間に将来追加される Provider を含め、各 Provider の登録元アプリが持つ `Read<Filter>` の範囲から算出された出力の受け取りを許可する";

pub(crate) const APPROVE_TOMBSTONE_NOTICE: &str = "過去に revoke された名前の再許可: 承認すると名前の tombstone が解除され、この Provider が approved になります";

/// A wildcard pattern (`*` or `<prefix>/*`) delegates future unoccupied names.
pub(crate) fn is_wildcard_pattern(pattern: &str) -> bool {
    pattern == "*" || pattern.ends_with("/*")
}

pub(crate) fn wildcard_patterns(patterns: &[String]) -> Vec<&str> {
    patterns
        .iter()
        .filter(|pattern| is_wildcard_pattern(pattern))
        .map(String::as_str)
        .collect()
}

fn format_pattern_list(patterns: &[String], delegation: &str) -> String {
    if patterns.is_empty() {
        return NO_PERMISSION.to_owned();
    }
    let joined = patterns.join(", ");
    let wildcards = wildcard_patterns(patterns);
    if wildcards.is_empty() {
        joined
    } else {
        format!(
            "{joined}（ワイルドカード {} は委譲: {delegation}）",
            wildcards.join(", ")
        )
    }
}

fn format_filter(filter: &Option<FilterSpec>) -> String {
    match filter {
        None => NO_PERMISSION.to_owned(),
        Some(FilterSpec::All) => "all".to_owned(),
        Some(FilterSpec::Kinds { kinds }) => {
            if kinds.is_empty() {
                NO_PERMISSION.to_owned()
            } else {
                format!("kinds: {}", kinds.join(", "))
            }
        }
    }
}

pub(crate) fn format_grant_spec_lines(grants: &GrantSpec) -> Vec<String> {
    vec![
        format!("read: {}", format_filter(&grants.read)),
        format!("write: {}", format_filter(&grants.write)),
        format!(
            "provide_patterns: {}",
            format_pattern_list(&grants.provide_patterns, PROVIDE_WILDCARD_DELEGATION)
        ),
        format!(
            "call_patterns: {}",
            format_pattern_list(&grants.call_patterns, CALL_WILDCARD_DELEGATION)
        ),
    ]
}

pub(crate) fn format_grant_spec(grants: &GrantSpec) -> String {
    format_grant_spec_lines(grants).join("\n")
}

fn string_array(value: Option<&Json>) -> Vec<String> {
    value
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(Json::as_str)
        .map(str::to_owned)
        .collect()
}

fn filter_from_json(value: Option<&Json>) -> Option<FilterSpec> {
    value.cloned().and_then(|value| {
        if value.is_null() {
            None
        } else {
            serde_json::from_value::<FilterSpec>(value).ok()
        }
    })
}

/// Render a grant object from the management API. Legacy `call`/`provide`
/// fields are deliberately ignored; only v2 pattern fields are displayed.
pub(crate) fn format_grant_json(grants: &Json) -> String {
    let read = filter_from_json(grants.get("read"));
    let write = filter_from_json(grants.get("write"));
    let provide_patterns = string_array(grants.get("provide_patterns"));
    let call_patterns = string_array(grants.get("call_patterns"));
    let lines = [
        format!("read: {}", format_filter(&read)),
        format!("write: {}", format_filter(&write)),
        format!(
            "provide_patterns: {}",
            format_pattern_list(&provide_patterns, PROVIDE_WILDCARD_DELEGATION)
        ),
        format!(
            "call_patterns: {}",
            format_pattern_list(&call_patterns, CALL_WILDCARD_DELEGATION)
        ),
    ];
    lines.join("\n")
}

/// One-line grant summary for list rows. The full multi-line rendering is in
/// the row detail pane.
pub(crate) fn format_grant_brief(grants: &Json) -> String {
    let provide_patterns = string_array(grants.get("provide_patterns"));
    let call_patterns = string_array(grants.get("call_patterns"));
    format!(
        "provide_patterns: {} / call_patterns: {}",
        format_pattern_list(&provide_patterns, PROVIDE_WILDCARD_DELEGATION),
        format_pattern_list(&call_patterns, CALL_WILDCARD_DELEGATION)
    )
}

pub(crate) fn short_id(id: &str) -> String {
    if id.chars().count() <= 16 {
        id.to_owned()
    } else {
        format!("{}…", id.chars().take(16).collect::<String>())
    }
}

/// Display an owner app by its OAuth client name, falling back to a shortened
/// `owner_app_id` when the app has no OAuth client (`owner_app_name: null`).
pub(crate) fn owner_display(provider: &Json) -> String {
    if let Some(name) = provider
        .get("owner_app_name")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return name.to_owned();
    }
    let id = provider
        .get("owner_app_id")
        .and_then(Json::as_str)
        .unwrap_or("-");
    short_id(id)
}

pub(crate) fn tombstones(list: &Json) -> BTreeSet<String> {
    string_array(list.get("tombstones")).into_iter().collect()
}

fn provider_summary_lines(provider: &Json, name_tombstoned: bool) -> Vec<String> {
    let status = provider["status"].as_str().unwrap_or("?");
    let tombstone = name_tombstoned || provider["tombstone"] == true;
    let reads = string_array(provider.get("reads"));
    let reads = if reads.is_empty() {
        "なし".to_owned()
    } else {
        reads.join(", ")
    };
    let owner_app_id = provider["owner_app_id"].as_str().unwrap_or("-");
    let mut lines = vec![
        format!(
            "provider_id: {}",
            provider["provider_id"].as_str().unwrap_or("-")
        ),
        format!("name: {}", provider["name"].as_str().unwrap_or("-")),
        format!("status: {status}"),
        format!(
            "tombstone: {}",
            if tombstone {
                "true（過去に revoke された名前。再承認で解除）"
            } else {
                "false"
            }
        ),
        format!("title: {}", provider["title"].as_str().unwrap_or("-")),
        format!(
            "description: {}",
            provider["description"].as_str().unwrap_or("-")
        ),
        format!(
            "owner: {} (owner_app_id: {})",
            owner_display(provider),
            owner_app_id
        ),
        format!(
            "manifest_digest: {}",
            provider["manifest_digest"].as_str().unwrap_or("-")
        ),
        format!("reads: {reads}"),
        format!(
            "max_concurrency: {}",
            provider["max_concurrency"].as_u64().unwrap_or(0)
        ),
        format!("connected: {}", provider["connected"] == true),
        format!(
            "contract_version: {}",
            provider["contract_version"].as_u64().unwrap_or(0)
        ),
    ];
    if let Some(approved_at) = provider["approved_at"].as_str() {
        lines.push(format!("approved_at: {approved_at}"));
    }
    if let Some(schema) = provider.get("input_schema") {
        lines.push(format!("input_schema: {schema}"));
    }
    if let Some(schema) = provider.get("output_schema") {
        lines.push(format!("output_schema: {schema}"));
    }
    if let Some(examples) = provider.get("examples").filter(|value| !value.is_null()) {
        lines.push(format!("examples: {examples}"));
    }
    if let Some(runtime) = provider.get("runtime").filter(|value| !value.is_null()) {
        lines.push(format!("runtime: {runtime}"));
    }
    lines
}

pub(crate) fn format_provider_summary(provider: &Json) -> String {
    provider_summary_lines(provider, provider["tombstone"] == true).join("\n")
}

pub(crate) fn format_provider_description(provider: &Json) -> String {
    provider_summary_lines(provider, provider["tombstone"] == true).join("\n")
}

const PROVIDER_STATES: [&str; 5] = [
    "pending",
    "approved",
    "superseded",
    "unregistered",
    "revoked",
];

/// Render every registration, all five states, top-level tombstones, and the
/// per-provider detail fields.
pub(crate) fn format_interpreter_list(value: &Json) -> String {
    let tombstone_names = tombstones(value);
    let providers = value["providers"].as_array().cloned().unwrap_or_default();
    let mut counts: BTreeMap<&str, usize> =
        PROVIDER_STATES.iter().map(|state| (*state, 0)).collect();
    for provider in &providers {
        if let Some(status) = provider["status"].as_str()
            && let Some(count) = counts.get_mut(status)
        {
            *count += 1;
        }
    }
    let mut lines = vec![format!(
        "states: pending={} approved={} superseded={} unregistered={} revoked={}",
        counts["pending"],
        counts["approved"],
        counts["superseded"],
        counts["unregistered"],
        counts["revoked"],
    )];
    let tombstones = if tombstone_names.is_empty() {
        "なし".to_owned()
    } else {
        tombstone_names
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    };
    lines.push(format!("tombstones: {tombstones}"));
    if providers.is_empty() {
        lines.push("providers: なし".to_owned());
    }
    for provider in &providers {
        let name = provider["name"].as_str().unwrap_or("");
        lines.push(String::new());
        lines.push(format!(
            "--- Provider ---{}",
            if tombstone_names.contains(name) {
                " [tombstone]"
            } else {
                ""
            }
        ));
        lines.extend(provider_summary_lines(
            provider,
            tombstone_names.contains(name),
        ));
    }
    lines.join("\n")
}

fn format_manifest(manifest: &ProviderManifest) -> String {
    let digest = interpreter::validate_manifest(manifest).unwrap_or_else(|_| "invalid".to_owned());
    let reads = if manifest.reads.is_empty() {
        "なし".to_owned()
    } else {
        manifest.reads.join(", ")
    };
    format!(
        "Provider: {} — {}\n  reads: {reads}\n  max_concurrency: {}\n  manifest_digest: {digest}\n  description: {}",
        manifest.name,
        manifest.title,
        manifest.effective_max_concurrency(),
        manifest.description
    )
}

fn connection_provider_lines(connection: &Json) -> Vec<String> {
    let manifests = connection
        .get("providers")
        .cloned()
        .and_then(|value| serde_json::from_value::<Vec<ProviderManifest>>(value).ok())
        .unwrap_or_default();
    if !manifests.is_empty() {
        return manifests.iter().map(format_manifest).collect();
    }
    let names = string_array(connection.get("provider_names"));
    if names.is_empty() {
        vec!["providers: なし".to_owned()]
    } else {
        names
            .into_iter()
            .map(|name| format!("Provider: {name}"))
            .collect()
    }
}

/// Render a `connect-list` connection, including the v3 offer's provider
/// manifests, pattern grants, wildcard delegation, and replacement flag.
pub(crate) fn format_connection_offer(connection: &Json) -> String {
    let id = connection["connection_id"].as_str().unwrap_or("-");
    let name = connection["name"].as_str().unwrap_or("?");
    let status = connection["status"].as_str().unwrap_or("?");
    let mut lines = vec![
        format!("connection_id: {id}"),
        format!("name: {name}"),
        format!("status: {status}"),
    ];
    if let Some(client_id) = connection["client_id"].as_str() {
        lines.push(format!("client_id: {client_id}"));
    }
    if connection["active"] == true {
        lines.push("active: true".to_owned());
    }
    lines.push("grants:".to_owned());
    for line in format_grant_json(&connection["grants"]).lines() {
        lines.push(format!("  {line}"));
    }
    let providers = connection_provider_lines(connection);
    if providers.len() == 1 && providers[0] == "providers: なし" {
        lines.push(providers[0].clone());
    } else {
        lines.push(format!("providers ({}):", providers.len()));
        for provider in providers {
            for line in provider.lines() {
                lines.push(format!("  {line}"));
            }
        }
    }
    if connection["provider_replace"] == true {
        lines.push("provider_replace: true（既存の承認済み Provider を置き換えます）".to_owned());
    } else {
        lines.push("provider_replace: false".to_owned());
    }
    lines.join("\n")
}

pub(crate) fn format_connection_list(value: &Json) -> String {
    let connections = value["connections"].as_array().cloned().unwrap_or_default();
    if connections.is_empty() {
        return "接続要求はありません".to_owned();
    }
    connections
        .iter()
        .map(|connection| format!("=== 接続要求 ===\n{}", format_connection_offer(connection)))
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn connection_provider_names(connection: &Json) -> Vec<String> {
    let manifests = connection
        .get("providers")
        .cloned()
        .and_then(|value| serde_json::from_value::<Vec<ProviderManifest>>(value).ok())
        .unwrap_or_default();
    if !manifests.is_empty() {
        return manifests
            .into_iter()
            .map(|manifest| manifest.name)
            .collect();
    }
    string_array(connection.get("provider_names"))
}

/// Map each replacement target name to the currently approved Provider's
/// `manifest_digest`, for `connect-approve.expected_manifest_digests`.
pub(crate) fn expected_manifest_digests(
    offer_provider_names: &[String],
    interpreter_list: &Json,
) -> BTreeMap<String, String> {
    let mut approved: BTreeMap<String, String> = BTreeMap::new();
    for provider in interpreter_list["providers"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if provider["status"].as_str() != Some("approved") {
            continue;
        }
        let (Some(name), Some(digest)) = (
            provider["name"].as_str(),
            provider["manifest_digest"].as_str(),
        ) else {
            continue;
        };
        approved.insert(name.to_owned(), digest.to_owned());
    }
    let mut expected = BTreeMap::new();
    for name in offer_provider_names {
        if let Some(digest) = approved.get(name) {
            expected.insert(name.clone(), digest.clone());
        }
    }
    expected
}

pub(crate) fn find_connection<'a>(connections: &'a Json, id: &str) -> Option<&'a Json> {
    connections["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|connection| connection["connection_id"].as_str() == Some(id))
}

pub(crate) fn find_provider<'a>(list: &'a Json, provider_id: &str) -> Option<&'a Json> {
    list["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|provider| provider["provider_id"].as_str() == Some(provider_id))
}

pub(crate) fn interpreter_approve_summary(
    provider_id: &str,
    name: Option<&str>,
    expected_manifest_digest: &str,
    replace: bool,
    tombstoned: bool,
) -> String {
    let name = name.map(|name| format!("「{name}」")).unwrap_or_default();
    let mut summary = format!(
        "Interpreter Provider {provider_id}{name} を承認 — expected_manifest_digest={expected_manifest_digest} replace={replace}"
    );
    if replace {
        summary.push_str("\n既存の承認済み Provider を置き換えます");
    }
    if tombstoned {
        summary.push_str(&format!("\n{APPROVE_TOMBSTONE_NOTICE}"));
    }
    summary
}

pub(crate) fn interpreter_revoke_summary(provider_id: &str, name: Option<&str>) -> String {
    let name = name.map(|name| format!("「{name}」")).unwrap_or_default();
    format!(
        "Interpreter Provider {provider_id}{name} を revoke — 名前{name}に tombstone が立ち、同名の再登録は所有者承認待ち (pending) になります"
    )
}

pub(crate) fn client_error_hint(error: &ClientError) -> Option<&'static str> {
    match error.api_code()? {
        ApiErrorCode::InterpreterNotApproved => Some(
            "承認対象は pending の Provider のみです。interpreter list で状態を確認してください",
        ),
        ApiErrorCode::InterpreterMismatch => Some(
            "対象の manifest_digest が現在の登録と一致しません。一覧を取り直して digest を確認してください",
        ),
        ApiErrorCode::InterpreterNameConflict => Some(
            "同名の承認済み Provider があります。置き換える場合は --replace を指定してください",
        ),
        ApiErrorCode::InvocationIdConflict => Some("同じ invocation_id の呼び出しが実行中です"),
        ApiErrorCode::InterpreterCancelled => Some("呼び出しはキャンセルされました"),
        ApiErrorCode::InterpreterBufferExhausted => {
            Some("ノード全体の応答バッファ上限に達しました。時間をおいて再試行してください")
        }
        ApiErrorCode::InterpreterInputTooLarge => {
            Some("呼び出し入力または本文が上限を超えています")
        }
        ApiErrorCode::InterpreterCapacity => {
            Some("同時実行数または登録件数の上限に達しました。時間をおいて再試行してください")
        }
        ApiErrorCode::InterpreterInvalidResponse => Some("Provider 応答が契約に違反しています"),
        ApiErrorCode::InterpreterUnavailable => Some("Provider が未接続または利用できません"),
        ApiErrorCode::InterpreterTimeout => Some("呼び出しがタイムアウトしました"),
        ApiErrorCode::Forbidden => Some(
            "権限がありません（provide_patterns / call_patterns または Read<Filter> を確認してください）",
        ),
        ApiErrorCode::NotFound => Some("対象が見つからないか、可視範囲外です"),
        _ => None,
    }
}

pub(crate) fn format_client_error(error: &ClientError) -> String {
    match client_error_hint(error) {
        Some(hint) => format!("{error} — {hint}"),
        None => error.to_string(),
    }
}

pub(crate) fn format_error(error: &(dyn std::error::Error + Send + Sync + 'static)) -> String {
    if let Some(client) = error.downcast_ref::<ClientError>() {
        return format_client_error(client);
    }
    error.to_string()
}

/// Enrich management responses with derived display strings while preserving
/// the original API fields.
pub(crate) fn enrich_interpreter_list(mut value: Json) -> Json {
    let display = format_interpreter_list(&value);
    if let Some(providers) = value["providers"].as_array_mut() {
        for provider in providers {
            let owner = owner_display(provider);
            let summary = format_provider_summary(provider);
            if let Some(object) = provider.as_object_mut() {
                object.insert("owner_display".to_owned(), json!(owner));
                object.insert("display".to_owned(), json!(summary));
            }
        }
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("display".to_owned(), json!(display));
    }
    value
}

pub(crate) fn enrich_provider(mut value: Json) -> Json {
    let owner = owner_display(&value);
    let display = format_provider_description(&value);
    if let Some(object) = value.as_object_mut() {
        object.insert("owner_display".to_owned(), json!(owner));
        object.insert("display".to_owned(), json!(display));
    }
    value
}

pub(crate) fn enrich_connect_list(mut value: Json) -> Json {
    let display = format_connection_list(&value);
    if let Some(connections) = value["connections"].as_array_mut() {
        for connection in connections {
            let offer_display = format_connection_offer(connection);
            if let Some(object) = connection.as_object_mut() {
                object.insert("display".to_owned(), json!(offer_display));
            }
        }
    }
    if let Some(object) = value.as_object_mut() {
        object.insert("display".to_owned(), json!(display));
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(name: &str) -> Json {
        json!({
            "contract_version": 2,
            "name": name,
            "title": "Title",
            "description": "Description",
            "reads": ["wiki"],
            "input_schema": {"type": "object"},
            "output_schema": {"type": "object"},
            "max_concurrency": 4,
        })
    }

    #[test]
    fn empty_patterns_are_displayed_as_no_permission() {
        let grants = json!({
            "read": {"type": "all"},
            "provide_patterns": [],
            "call_patterns": [],
        });
        let text = format_grant_json(&grants);
        assert!(text.contains(&format!("write: {NO_PERMISSION}")), "{text}");
        assert!(
            text.contains(&format!("provide_patterns: {NO_PERMISSION}")),
            "{text}"
        );
        assert!(
            text.contains(&format!("call_patterns: {NO_PERMISSION}")),
            "{text}"
        );
    }

    #[test]
    fn wildcard_patterns_show_delegation_semantics() {
        let grants = json!({
            "read": {"type": "kinds", "kinds": ["wiki"]},
            "write": null,
            "provide_patterns": ["wiki/*"],
            "call_patterns": ["*", "mote/threads"],
        });
        let text = format_grant_json(&grants);
        assert!(text.contains(PROVIDE_WILDCARD_DELEGATION), "{text}");
        assert!(text.contains(CALL_WILDCARD_DELEGATION), "{text}");
        assert!(text.contains("mote/threads"), "{text}");
        assert!(
            !text.contains("wiki/* は委譲") || text.contains("wiki/*"),
            "{text}"
        );
    }

    #[test]
    fn exact_patterns_do_not_claim_wildcard_delegation() {
        let grants = GrantSpec {
            read: None,
            write: None,
            provide_patterns: vec!["wiki/outline".into()],
            call_patterns: vec!["wiki/outline".into()],
        };
        let text = format_grant_spec(&grants);
        assert!(!text.contains(PROVIDE_WILDCARD_DELEGATION), "{text}");
        assert!(!text.contains(CALL_WILDCARD_DELEGATION), "{text}");
        assert!(text.contains(&format!("read: {NO_PERMISSION}")), "{text}");
        assert!(text.contains(&format!("write: {NO_PERMISSION}")), "{text}");
    }

    #[test]
    fn owner_name_falls_back_to_short_owner_app_id() {
        let provider = json!({
            "provider_id": "aa".repeat(32),
            "owner_app_id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "owner_app_name": null,
            "name": "wiki/outline",
            "status": "approved",
            "tombstone": false,
            "title": "Outline",
            "description": "desc",
            "reads": ["wiki"],
            "manifest_digest": "bb".repeat(32),
            "connected": true,
            "max_concurrency": 8,
            "contract_version": 2,
        });
        assert_eq!(owner_display(&provider), "0123456789abcdef…");
        let summary = format_provider_summary(&provider);
        assert!(summary.contains("owner: 0123456789abcdef…"), "{summary}");
        assert!(
            summary.contains(&format!("manifest_digest: {}", "bb".repeat(32))),
            "{summary}"
        );
        assert!(summary.contains("max_concurrency: 8"), "{summary}");
        assert!(summary.contains("connected: true"), "{summary}");
    }

    #[test]
    fn interpreter_list_shows_all_five_states_and_tombstones() {
        let list = json!({
            "providers": [
                {"provider_id": "01", "owner_app_id": "aa", "owner_app_name": "wiki", "name": "wiki/a", "status": "pending", "title": "a", "description": "d", "reads": [], "manifest_digest": "00", "connected": false, "max_concurrency": 8, "contract_version": 2},
                {"provider_id": "02", "owner_app_id": "aa", "owner_app_name": "wiki", "name": "wiki/b", "status": "approved", "title": "b", "description": "d", "reads": ["wiki"], "manifest_digest": "11", "connected": true, "max_concurrency": 8, "contract_version": 2},
                {"provider_id": "03", "owner_app_id": "aa", "owner_app_name": null, "name": "wiki/c", "status": "superseded", "title": "c", "description": "d", "reads": [], "manifest_digest": "22", "connected": false, "max_concurrency": 8, "contract_version": 2},
                {"provider_id": "04", "owner_app_id": "aa", "owner_app_name": null, "name": "wiki/d", "status": "unregistered", "title": "d", "description": "d", "reads": [], "manifest_digest": "33", "connected": false, "max_concurrency": 8, "contract_version": 2},
                {"provider_id": "05", "owner_app_id": "aa", "owner_app_name": null, "name": "wiki/e", "status": "revoked", "tombstone": true, "title": "e", "description": "d", "reads": [], "manifest_digest": "44", "connected": false, "max_concurrency": 8, "contract_version": 2}
            ],
            "tombstones": ["wiki/e"]
        });
        let text = format_interpreter_list(&list);
        for state in PROVIDER_STATES {
            assert!(text.contains(state), "{state} missing: {text}");
        }
        assert!(
            text.contains("states: pending=1 approved=1 superseded=1 unregistered=1 revoked=1"),
            "{text}"
        );
        assert!(text.contains("tombstones: wiki/e"), "{text}");
        assert!(text.contains("tombstone: true"), "{text}");
        assert!(text.contains("owner: aa (owner_app_id: aa)"), "{text}");
    }

    #[test]
    fn connection_offer_displays_providers_grants_and_wildcard_delegation() {
        let connection = json!({
            "connection_id": "c1",
            "name": "harmion-mcp",
            "status": "pending",
            "grants": {
                "read": {"type": "kinds", "kinds": ["wiki", "mote"]},
                "call_patterns": ["wiki/*", "mote/*"],
                "provide_patterns": []
            },
            "providers": [manifest("wiki/outline")],
            "provider_replace": true
        });
        let text = format_connection_offer(&connection);
        assert!(text.contains("harmion-mcp"), "{text}");
        assert!(
            text.contains("provide_patterns: 権限なし（不可）"),
            "{text}"
        );
        assert!(text.contains("write: 権限なし（不可）"), "{text}");
        assert!(text.contains(CALL_WILDCARD_DELEGATION), "{text}");
        assert!(text.contains("Provider: wiki/outline — Title"), "{text}");
        assert!(text.contains("reads: wiki"), "{text}");
        assert!(text.contains("provider_replace: true"), "{text}");
    }

    #[test]
    fn expected_manifest_digests_only_cover_approved_replacement_targets() {
        let list = json!({
            "providers": [
                {"name": "wiki/a", "status": "approved", "manifest_digest": "digest-a"},
                {"name": "wiki/b", "status": "pending", "manifest_digest": "digest-b"},
                {"name": "wiki/c", "status": "approved", "manifest_digest": "digest-c"}
            ]
        });
        let expected = expected_manifest_digests(
            &["wiki/a".into(), "wiki/b".into(), "wiki/missing".into()],
            &list,
        );
        assert_eq!(expected.len(), 1);
        assert_eq!(expected.get("wiki/a").map(String::as_str), Some("digest-a"));
    }

    #[test]
    fn approval_and_revoke_summaries_name_tombstone_effects() {
        let approve =
            interpreter_approve_summary("p1", Some("wiki/a"), &"ab".repeat(32), true, true);
        assert!(approve.contains("expected_manifest_digest="), "{approve}");
        assert!(approve.contains("replace=true"), "{approve}");
        assert!(approve.contains(APPROVE_TOMBSTONE_NOTICE), "{approve}");
        let revoke = interpreter_revoke_summary("p1", Some("wiki/a"));
        assert!(revoke.contains("tombstone"), "{revoke}");
        assert!(revoke.contains("pending"), "{revoke}");
    }

    #[test]
    fn client_errors_map_to_contract_guidance() {
        for (code, status, needle) in [
            ("interpreter_not_approved", 409, "pending"),
            ("interpreter_mismatch", 409, "manifest_digest"),
            ("invocation_id_conflict", 409, "invocation_id"),
            ("interpreter_cancelled", 409, "キャンセル"),
            ("interpreter_buffer_exhausted", 503, "バッファ"),
        ] {
            let error = ClientError::Api(harmion_client::ApiError {
                status,
                code: Some(ApiErrorCode::from_code(code)),
                index: None,
                body: Vec::new(),
            });
            let text = format_client_error(&error);
            assert!(text.contains(&format!("HTTP {status}")), "{code}: {text}");
            assert!(text.contains(code), "{code}: {text}");
            assert!(text.contains(needle), "{code}: {text}");
        }
        assert!(
            client_error_hint(&ClientError::Api(harmion_client::ApiError {
                status: 409,
                code: Some(ApiErrorCode::Other("unknown_v2_code".into())),
                index: None,
                body: Vec::new(),
            }))
            .is_none()
        );
    }
}
