//! HTTP adapters for integrated OAuth connection requests.
use crate::{Error, SharedStore, SystemHost};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use harmion_node::access::{Credential, Filter, Grants};
use harmion_node::application::Host;
use harmion_node::{connect as node_connect, storage::Store};
use harmion_protocol::connect::{
    ConnectionApproval, ConnectionCompleteRequest, ConnectionCompletion, ConnectionStarted,
    ConnectionStatusRequest, ProviderConnectionInfo, TokenRequest, TokenResponse, decode_offer,
    hex_connection_id,
};
use harmion_protocol::{AppId, GrantSpec, hex, unhex};
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Mutex, OnceLock},
};

const COMPLETION_CACHE_TTL: i64 = 60_000_000;
const COMPLETION_CACHE_MAX: usize = 128;
/// Unauthenticated `connect-start` requests are cheap to send and create a
/// durable pending row. Keep a per-process budget well below the pending slot
/// count; the store also evicts the oldest unapproved request at capacity.
const CONNECT_START_BURST: u32 = 8;
const CONNECT_START_WINDOW_MICROS: i64 = 60_000_000;

struct StartBudget {
    window: i64,
    count: u32,
}

fn start_budget() -> &'static Mutex<StartBudget> {
    static BUDGET: OnceLock<Mutex<StartBudget>> = OnceLock::new();
    BUDGET.get_or_init(|| {
        Mutex::new(StartBudget {
            window: 0,
            count: 0,
        })
    })
}

fn allow_connect_start(now: i64) -> bool {
    let Ok(mut budget) = start_budget().lock() else {
        return false;
    };
    if now < budget.window || now - budget.window >= CONNECT_START_WINDOW_MICROS {
        budget.window = now;
        budget.count = 0;
    }
    if budget.count >= CONNECT_START_BURST {
        return false;
    }
    budget.count += 1;
    true
}

struct CachedCompletion {
    expires_at: i64,
    response: Json,
}

fn completion_cache() -> &'static Mutex<BTreeMap<[u8; 32], CachedCompletion>> {
    static CACHE: OnceLock<Mutex<BTreeMap<[u8; 32], CachedCompletion>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn cached_completion(key: [u8; 32], now: i64) -> Result<Option<Json>, Error> {
    let mut cache = completion_cache()
        .lock()
        .map_err(|_| harmion_node::Error::Storage("completion cache poisoned".into()))?;
    cache.retain(|_, entry| entry.expires_at > now);
    Ok(cache.get(&key).map(|entry| entry.response.clone()))
}

fn remember_completion(key: [u8; 32], response: Json) {
    let Ok(mut cache) = completion_cache().lock() else {
        return;
    };
    let now = SystemHost.now_micros();
    cache.retain(|_, entry| entry.expires_at > now);
    if cache.len() >= COMPLETION_CACHE_MAX
        && let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, entry)| entry.expires_at)
            .map(|(key, _)| *key)
    {
        cache.remove(&oldest);
    }
    cache.insert(
        key,
        CachedCompletion {
            expires_at: now.saturating_add(COMPLETION_CACHE_TTL),
            response,
        },
    );
}

pub(crate) async fn handle_public<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    operation: &str,
    body: Vec<u8>,
) -> Result<Json, Error> {
    match operation {
        "connect-start" => {
            if !allow_connect_start(SystemHost.now_micros()) {
                return Err(Error::ConnectionCapacity);
            }
            let offer = decode_offer(&body)?;
            let started = store
                .run(move |s| node_connect::start(s, &mut SystemHost, offer))
                .await?;
            Ok(serde_json::to_value(ConnectionStarted {
                connection_id: hex_connection_id(started.id),
                request_secret: hex(&started.secret),
                expires_at: started.expires_at.to_string(),
            })
            .map_err(|_| harmion_node::Error::InvalidRequest)?)
        }
        "connect-status" => {
            let request: ConnectionStatusRequest = decode(&body)?;
            let id = harmion_protocol::connect::connection_id(&request.connection_id)?;
            let secret = unhex(&request.request_secret)?;
            let view = store
                .run(move |s| node_connect::status(s, &mut SystemHost, id, secret))
                .await?;
            Ok(serde_json::to_value(view).map_err(|_| harmion_node::Error::InvalidRequest)?)
        }
        "connect-cancel" => {
            let request: ConnectionStatusRequest = decode(&body)?;
            let id = harmion_protocol::connect::connection_id(&request.connection_id)?;
            let secret = unhex(&request.request_secret)?;
            let cancelled = store
                .run(move |s| node_connect::cancel(s, id, secret))
                .await?;
            Ok(json!({"cancelled": cancelled}))
        }
        "connect-complete" => {
            let request: ConnectionCompleteRequest = decode(&body)?;
            let id = harmion_protocol::connect::connection_id(&request.connection_id)?;
            let secret = unhex(&request.request_secret)?;
            let key = Credential::from_bytes(secret).verifier();
            let now = SystemHost.now_micros();
            if let Some(response) = cached_completion(key, now)? {
                return Ok(response);
            }
            let completion = store
                .run(move |s| node_connect::complete(s, &mut SystemHost, id, secret))
                .await?;
            let provider_ids = if completion.providers.is_empty() {
                completion.provider.into_iter().collect()
            } else {
                completion.providers.clone()
            };
            let providers = provider_ids
                .iter()
                .enumerate()
                .map(|(index, provider)| ProviderConnectionInfo {
                    provider_id: hex(&provider.0),
                    name: completion
                        .provider_names
                        .get(index)
                        .cloned()
                        .unwrap_or_default(),
                })
                .collect::<Vec<_>>();
            let provider = providers.first().cloned();
            let response = serde_json::to_value(ConnectionCompletion {
                code: hex(&completion.code),
                expires_in: harmion_protocol::connect::AUTHORIZATION_CODE_TTL_SECONDS,
                client_id: hex(&completion.app.0),
                provider,
                providers,
            })
            .map_err(|_| harmion_node::Error::InvalidRequest)?;
            remember_completion(key, response.clone());
            Ok(response)
        }
        _ => Err(harmion_node::Error::InvalidRequest.into()),
    }
}

/// Local token endpoint. Authorization codes and refresh tokens are the proof;
/// there is no redirect URI or PKCE verifier. Responses keep the OAuth-shaped
/// JSON (`grant_type`, access/refresh tokens, scope, expiry).
pub(crate) async fn handle_token<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    body: &[u8],
) -> Result<Json, Error> {
    let request: TokenRequest = decode(body)?;
    let (client, tokens) = match request {
        TokenRequest::AuthorizationCode { client_id, code } => {
            let client = AppId(unhex(&client_id).map_err(|_| harmion_node::Error::InvalidRequest)?);
            let code: [u8; 32] =
                unhex(&code).map_err(|_| harmion_node::Error::OAuthInvalidGrant)?;
            let tokens = store
                .run(move |s| {
                    harmion_node::oauth::exchange_connection_code(s, &mut SystemHost, client, code)
                })
                .await?;
            (client, tokens)
        }
        TokenRequest::RefreshToken {
            client_id,
            refresh_token,
        } => {
            let client = AppId(unhex(&client_id).map_err(|_| harmion_node::Error::InvalidRequest)?);
            let refresh: [u8; 32] =
                unhex(&refresh_token).map_err(|_| harmion_node::Error::OAuthInvalidGrant)?;
            let tokens = store
                .run(move |s| harmion_node::oauth::refresh(s, &mut SystemHost, client, refresh))
                .await?;
            (client, tokens)
        }
    };
    serde_json::to_value(TokenResponse {
        token_type: "Bearer".to_owned(),
        access_token: hex(tokens.access.expose_bytes()),
        refresh_token: hex(&tokens.refresh),
        expires_in: tokens.expires_in,
        scope: format_scope(&tokens.grants),
        client_id: hex(&client.0),
    })
    .map_err(|_| harmion_node::Error::InvalidRequest.into())
}

fn format_scope(grants: &Grants) -> String {
    let mut scopes = Vec::new();
    for (permission, filter) in [("read", &grants.read), ("write", &grants.write)] {
        match filter {
            Some(Filter::All) => scopes.push(format!("{permission}:all")),
            Some(Filter::Kinds(kinds)) => scopes.extend(
                kinds
                    .iter()
                    .map(|kind| format!("{permission}:kind:{}", URL_SAFE_NO_PAD.encode(kind))),
            ),
            None => {}
        }
    }
    for pattern in &grants.call_patterns {
        scopes.push(format!("call:{}", URL_SAFE_NO_PAD.encode(pattern)));
    }
    for pattern in &grants.provide_patterns {
        scopes.push(format!("provide:{}", URL_SAFE_NO_PAD.encode(pattern)));
    }
    scopes.join(" ")
}

pub(crate) async fn handle_admin<S: Store + Send + 'static>(
    store: &SharedStore<S>,
    operation: &str,
    body: Vec<u8>,
) -> Result<Json, Error> {
    let actor = harmion_node::access::Actor::Owner;
    match operation {
        "connect-list" if body.is_empty() => {
            let now = SystemHost.now_micros();
            let requests = store
                .run(move |s| node_connect::list(s, actor.clone(), now))
                .await?;
            let active_apps = store
                .run(move |s| {
                    s.transaction(|tx| {
                        let mut active = HashSet::new();
                        for app in tx.apps()? {
                            if app.revoked || app.expires_at <= now {
                                continue;
                            }
                            if tx.oauth_app_has_family(app.id, now)? {
                                active.insert(app.id.0);
                            }
                        }
                        Ok(active)
                    })
                })
                .await?;
            let connections = requests
                .iter()
                .map(|request| connection_json(request, &active_apps))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"connections": connections}))
        }
        "connect-approve" => {
            let request: ConnectionApproval = decode(&body)?;
            let id = harmion_protocol::connect::connection_id(&request.connection_id)?;
            let allow = request.allow;
            let replace = request.replace;
            let expected_manifest_digests = request.expected_manifest_digests;
            let expires_at = request
                .expires_at
                .as_deref()
                .map(str::parse::<i64>)
                .transpose()
                .map_err(|_| harmion_node::Error::InvalidRequest)?;
            let before = crate::interpreter::Service::snapshot_registrations(store).await?;
            let result = store
                .run(move |s| {
                    node_connect::approve(
                        s,
                        &mut SystemHost,
                        actor.clone(),
                        id,
                        node_connect::ApprovalOptions {
                            allow,
                            replace,
                            expires_at,
                            expected_manifest_digests: expected_manifest_digests.as_ref(),
                        },
                    )
                })
                .await?;
            let after = crate::interpreter::Service::snapshot_registrations(store).await;
            if let Ok(after) = &after {
                store.interpreter.record_registry_diff(&before, after).await;
            }
            if let Some(app) = result.app
                && let Some(grants) = result.grants.clone()
            {
                store.interpreter.record_app_grants_change(app);
                store
                    .interpreter
                    .app_changed(store, app, &grants, false)
                    .await;
            }
            store
                .interpreter
                .apply_detach_targets(store, &result.detached)
                .await;
            if let Err(error) = after {
                tracing::warn!(%error, "failed to snapshot interpreter registrations");
            }
            if result.app.is_some() {
                store.changes.send_replace(());
            }
            let provider_ids = result
                .providers
                .iter()
                .map(|provider| hex(&provider.0))
                .collect::<Vec<_>>();
            let provider_names = result.provider_names.clone();
            let replaced_provider_ids = result
                .replaced_providers
                .iter()
                .map(|provider| hex(&provider.0))
                .collect::<Vec<_>>();
            Ok(json!({
                "connection_id": hex_connection_id(id),
                "status": result.status.as_str(),
                "app_id": result.app.map(|app| hex(&app.0)),
                "provider_id": result.provider.map(|provider| hex(&provider.0)),
                "provider_ids": provider_ids,
                "provider_names": provider_names,
                "replaced_provider_id": result.replaced.map(|provider| hex(&provider.0)),
                "replaced_provider_ids": replaced_provider_ids,
            }))
        }
        _ => Err(harmion_node::Error::InvalidRequest.into()),
    }
}

fn connection_json(
    request: &node_connect::ConnectionRequest,
    active_apps: &HashSet<[u8; 32]>,
) -> Result<Json, Error> {
    let providers = request.provider_registrations()?;
    let provider_names = providers
        .iter()
        .map(|registration| registration.name.clone())
        .collect::<Vec<_>>();
    let provider_ids = request
        .all_provider_ids()
        .iter()
        .map(|provider| hex(&provider.0))
        .collect::<Vec<_>>();
    // A completed request is only still usable if its app is not revoked or
    // expired and keeps an OAuth family. Anything else is history.
    let active = request.status == harmion_protocol::connect::ConnectionStatus::Completed
        && request.app.is_some_and(|app| active_apps.contains(&app.0));
    Ok(json!({
        "connection_id": hex_connection_id(request.id),
        "name": request.name,
        "client_id": request.client.map(|app| hex(&app.0)),
        "status": request.status.as_str(),
        "active": active,
        "grants": GrantSpec::from(request.grants.clone()),
        "provider": providers.first(),
        "providers": providers,
        "provider_names": provider_names,
        "provider_replace": request.provider_replace,
        "app_id": request.app.map(|app| hex(&app.0)),
        "provider_id": provider_ids.first(),
        "provider_ids": provider_ids,
        "created_at": request.created_at.to_string(),
        "expires_at": request.expires_at.to_string(),
        "approved_at": request.approved_at.map(|value| value.to_string()),
        "completed_at": request.completed_at.map(|value| value.to_string()),
    }))
}

fn decode<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    if body.len() > 16 * 1024 {
        return Err(harmion_node::Error::InvalidRequest.into());
    }
    serde_json::from_slice(body).map_err(|_| harmion_node::Error::InvalidRequest.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use harmion_node::access::Grants;
    use harmion_protocol::connect::{ConnectionId, ConnectionStatus};
    use harmion_protocol::interpreter::{ProviderManifest, RuntimeKind};

    fn manifest(name: &str) -> ProviderManifest {
        ProviderManifest {
            contract_version: harmion_protocol::interpreter::CONTRACT_VERSION,
            name: name.into(),
            title: "Title".into(),
            description: "Description".into(),
            reads: vec!["ledger".into()],
            input_schema: json!({"type": "object"}),
            output_schema: json!({"type": "object"}),
            examples: None,
            max_concurrency: None,
            runtime: Some(harmion_protocol::interpreter::ManifestRuntime {
                kind: RuntimeKind::ExternalProcess,
                instance_id: None,
            }),
        }
    }

    #[test]
    fn connection_json_lists_every_provider_and_keeps_the_legacy_first() {
        let providers = vec![manifest("ledger/balance"), manifest("wiki/outline")];
        let mut request = node_connect::ConnectionRequest {
            id: ConnectionId([1; 32]),
            secret_verifier: [0; 32],
            name: "Multi provider app".into(),
            redirect: String::new(),
            web_origin: None,
            client: None,
            challenge: [2; 32],
            state: String::new(),
            grants: Grants {
                call_patterns: vec!["ledger/*".into(), "wiki/*".into()],
                provide_patterns: ["ledger/balance", "wiki/outline"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                ..Default::default()
            },
            provider_manifest: Some(serde_json::to_vec(&providers).unwrap()),
            provider_replace: true,
            status: ConnectionStatus::Pending,
            created_at: 10,
            expires_at: 20,
            approved_at: None,
            completed_at: None,
            app: None,
            provider_id: None,
            provider_ids: Vec::new(),
        };
        let value = connection_json(&request, &HashSet::new()).unwrap();
        assert_eq!(value["provider"]["name"], "ledger/balance");
        assert_eq!(value["providers"].as_array().unwrap().len(), 2);
        assert_eq!(
            value["provider_names"],
            json!(["ledger/balance", "wiki/outline"])
        );
        assert_eq!(
            value["grants"]["provide_patterns"],
            json!(["ledger/balance", "wiki/outline"])
        );
        assert_eq!(
            value["grants"]["call_patterns"],
            json!(["ledger/*", "wiki/*"])
        );
        assert_eq!(value["provider_replace"], true);
        assert_eq!(value["active"], false);

        request.status = ConnectionStatus::Completed;
        request.app = Some(harmion_protocol::AppId([7; 32]));
        let active: HashSet<[u8; 32]> = [[7; 32]].into_iter().collect();
        assert_eq!(connection_json(&request, &active).unwrap()["active"], true);
        assert_eq!(
            connection_json(&request, &HashSet::new()).unwrap()["active"],
            false
        );
    }
}
