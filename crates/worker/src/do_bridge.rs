//! wasm-bindgen boundary for the Cloudflare Durable Object host.
//!
//! Compiled only for `wasm32`. The host provides synchronous `transactionSync`
//! and `sql.exec` primitives; this module adapts them to the `SqlHost`/`KvHost`
//! contracts used by the peer-only Worker store and the durable challenge store.
//! It performs no network I/O, TLS, routing or authentication policy.
use crate::{
    admin,
    challenge::WorkerChallenges,
    entry::{self, HostContext, Request},
    kv::{HostError, KvHost, KvTransaction, Row},
    sql::{SqlHost, SqlTransaction, SqlValue},
    store::{StoreCache, WorkerStore},
};
use harmion_domain::{ClusterId, NodeId};
use harmion_node::{
    Error as NodeError,
    https_peer::{self, ChallengeStore, Config},
    membership_state::MembershipSigner,
    provisioning::{self, Manifest},
    storage::{Identity, Store},
};
use harmion_protocol::https_peer::{CHALLENGE_PATH, EXCHANGE_PATH, Frame, MAX_FRAME_BYTES};
use harmion_protocol::{LogEpoch, hex, membership::Certificate, unhex, unhex_bytes};
use js_sys::{Array, Object, Reflect, Uint8Array};
use serde::Deserialize;
use std::sync::Mutex;
use wasm_bindgen::{JsCast, JsValue, prelude::*};

#[wasm_bindgen(module = "host-api")]
extern "C" {
    /// Runs `callback` inside `handle`'s synchronous durable transaction. The
    /// Durable Object handle is passed explicitly per call so concurrent
    /// handlers on different DOs sharing one isolate can never swap storage.
    #[wasm_bindgen(catch)]
    fn transaction(handle: &JsValue, callback: &JsValue) -> Result<JsValue, JsValue>;
    /// Executes one SQL statement with positional parameters inside the current
    /// transaction and returns an array of row arrays.
    #[wasm_bindgen(js_name = sqlExec, catch)]
    fn sql_exec(handle: &JsValue, sql: &str, params: JsValue) -> Result<JsValue, JsValue>;
    /// 32 cryptographically random bytes from the runtime.
    #[wasm_bindgen(js_name = randomBytes, catch)]
    fn random_bytes() -> Result<Uint8Array, JsValue>;
}

pub(crate) fn random_bytes32() -> Result<[u8; 32], JsValue> {
    let bytes = random_bytes()?;
    if bytes.length() < 32 {
        return Err(JsValue::from_str("short host randomness"));
    }
    let mut out = [0u8; 32];
    bytes.slice(0, 32).copy_to(&mut out);
    Ok(out)
}

fn describe(error: JsValue) -> String {
    error
        .as_string()
        .or_else(|| {
            Reflect::get(&error, &JsValue::from_str("message"))
                .ok()
                .and_then(|value| value.as_string())
        })
        .unwrap_or_else(|| "host error".to_owned())
}

/// Runs one host transaction. Returning `Err` makes the callback throw, which
/// rolls back; the original Rust error is retained and returned afterwards.
fn host_transaction<T>(
    handle: &JsValue,
    mut run: impl FnMut() -> Result<T, HostError>,
) -> Result<T, HostError> {
    let mut outcome: Option<Result<T, HostError>> = None;
    {
        let mut callback = || -> Result<JsValue, JsValue> {
            let result = run();
            let rollback = result.is_err();
            outcome = Some(result);
            if rollback {
                Err(JsValue::from_str("harmion rollback"))
            } else {
                Ok(JsValue::UNDEFINED)
            }
        };
        let callback = ScopedClosure::borrow_mut_assert_unwind_safe(&mut callback);
        let committed = transaction(handle, callback.as_ref()).is_ok();
        drop(callback);
        match outcome {
            Some(Ok(value)) if committed => Ok(value),
            Some(Err(error)) => Err(error),
            Some(Ok(_)) => Err(HostError("transaction did not commit".into())),
            None => Err(HostError("host did not invoke the transaction".into())),
        }
    }
}

fn to_js(value: &SqlValue) -> JsValue {
    match value {
        SqlValue::Null => JsValue::NULL,
        SqlValue::Int(value) => JsValue::from_f64(*value as f64),
        SqlValue::Text(text) => JsValue::from_str(text),
        SqlValue::Blob(bytes) => Uint8Array::from(bytes.as_slice()).into(),
    }
}

fn params_js(params: &[SqlValue]) -> JsValue {
    let array = Array::new_with_length(params.len() as u32);
    for (index, value) in params.iter().enumerate() {
        array.set(index as u32, to_js(value));
    }
    array.into()
}

fn from_js(value: &JsValue) -> Result<SqlValue, HostError> {
    if value.is_null() || value.is_undefined() {
        return Ok(SqlValue::Null);
    }
    if let Some(number) = value.as_f64() {
        return Ok(SqlValue::Int(number as i64));
    }
    if let Some(text) = value.as_string() {
        return Ok(SqlValue::Text(text));
    }
    if let Some(bytes) = value.dyn_ref::<Uint8Array>() {
        return Ok(SqlValue::Blob(bytes.to_vec()));
    }
    Err(HostError("unsupported SQL value type".into()))
}

struct DoSqlTransaction<'a> {
    handle: &'a JsValue,
}

impl SqlTransaction for DoSqlTransaction<'_> {
    fn execute(&mut self, sql: &str, params: &[SqlValue]) -> Result<usize, HostError> {
        sql_exec(self.handle, sql, params_js(params))
            .map_err(|error| HostError(describe(error)))?;
        Ok(0)
    }
    fn query(&mut self, sql: &str, params: &[SqlValue]) -> Result<Vec<Vec<SqlValue>>, HostError> {
        let rows = sql_exec(self.handle, sql, params_js(params))
            .map_err(|error| HostError(describe(error)))?;
        let rows: Array = rows
            .dyn_into()
            .map_err(|_| HostError("SQL rows are not an array".into()))?;
        let mut result = Vec::with_capacity(rows.length() as usize);
        for index in 0..rows.length() {
            let row = rows.get(index);
            let row: Array = row
                .dyn_into()
                .map_err(|_| HostError("SQL row is not an array".into()))?;
            let mut values = Vec::with_capacity(row.length() as usize);
            for column in 0..row.length() {
                values.push(from_js(&row.get(column))?);
            }
            result.push(values);
        }
        Ok(result)
    }
}

/// The peer-only node store's SQL host over `transactionSync`.
pub(crate) struct DoSqlHost {
    handle: JsValue,
}

impl DoSqlHost {
    pub(crate) fn new(handle: JsValue) -> Self {
        Self { handle }
    }
}

impl SqlHost for DoSqlHost {
    fn transaction<T>(
        &mut self,
        f: impl FnOnce(&mut dyn SqlTransaction) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let handle = &self.handle;
        let mut f = Some(f);
        host_transaction(handle, move || {
            let f = f.take().ok_or_else(|| HostError("repeated call".into()))?;
            f(&mut DoSqlTransaction { handle })
        })
    }
    fn sync(&mut self) -> Result<(), HostError> {
        // The JS host awaits `storage.sync()` after the export returns and before
        // releasing the response; the Rust side cannot await.
        Ok(())
    }
}

struct DoKvTransaction<'a> {
    handle: &'a JsValue,
}

impl KvTransaction for DoKvTransaction<'_> {
    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, HostError> {
        let mut tx = DoSqlTransaction {
            handle: self.handle,
        };
        let rows = tx
            .query(
                "SELECT v FROM kv WHERE k = ?",
                &[SqlValue::Blob(key.to_vec())],
            )
            .map_err(|error| HostError(error.0))?;
        Ok(rows.first().and_then(|row| match row.first() {
            Some(SqlValue::Blob(bytes)) => Some(bytes.clone()),
            Some(SqlValue::Text(text)) => Some(text.as_bytes().to_vec()),
            _ => None,
        }))
    }
    fn put(&mut self, key: &[u8], value: Vec<u8>) -> Result<(), HostError> {
        let mut tx = DoSqlTransaction {
            handle: self.handle,
        };
        tx.execute(
            "INSERT INTO kv (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
            &[SqlValue::Blob(key.to_vec()), SqlValue::Blob(value)],
        )
        .map_err(|error| HostError(error.0))?;
        Ok(())
    }
    fn delete(&mut self, key: &[u8]) -> Result<(), HostError> {
        let mut tx = DoSqlTransaction {
            handle: self.handle,
        };
        tx.execute(
            "DELETE FROM kv WHERE k = ?",
            &[SqlValue::Blob(key.to_vec())],
        )
        .map_err(|error| HostError(error.0))?;
        Ok(())
    }
    fn range(&mut self, prefix: &[u8], limit: usize) -> Result<Vec<Row>, HostError> {
        let mut tx = DoSqlTransaction {
            handle: self.handle,
        };
        let rows = tx
            .query(
                "SELECT k, v FROM kv WHERE substr(k, 1, ?) = ? ORDER BY k LIMIT ?",
                &[
                    SqlValue::Int(prefix.len() as i64),
                    SqlValue::Blob(prefix.to_vec()),
                    SqlValue::Int(limit as i64),
                ],
            )
            .map_err(|error| HostError(error.0))?;
        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            let [SqlValue::Blob(key), SqlValue::Blob(value), ..] = row.as_slice() else {
                return Err(HostError("unexpected KV row".into()));
            };
            result.push((key.clone(), value.clone()));
        }
        Ok(result)
    }
    fn range_from(
        &mut self,
        prefix: &[u8],
        after: &[u8],
        limit: usize,
    ) -> Result<Vec<Row>, HostError> {
        let mut tx = DoSqlTransaction {
            handle: self.handle,
        };
        let rows = tx
            .query(
                "SELECT k, v FROM kv WHERE substr(k, 1, ?) = ? AND k > ? ORDER BY k LIMIT ?",
                &[
                    SqlValue::Int(prefix.len() as i64),
                    SqlValue::Blob(prefix.to_vec()),
                    SqlValue::Blob(after.to_vec()),
                    SqlValue::Int(limit as i64),
                ],
            )
            .map_err(|error| HostError(error.0))?;
        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            let [SqlValue::Blob(key), SqlValue::Blob(value), ..] = row.as_slice() else {
                return Err(HostError("unexpected KV row".into()));
            };
            result.push((key.clone(), value.clone()));
        }
        Ok(result)
    }
}

/// Challenge KV over the same SQL transaction boundary. This avoids the
/// asynchronous Durable Object KV API, which cannot join a synchronous CAS.
struct DoKv {
    handle: JsValue,
}

impl KvHost for DoKv {
    fn transaction<T>(
        &mut self,
        f: impl FnOnce(&mut dyn KvTransaction) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let handle = &self.handle;
        let mut f = Some(f);
        host_transaction(handle, move || {
            let f = f.take().ok_or_else(|| HostError("repeated call".into()))?;
            f(&mut DoKvTransaction { handle })
        })
    }
    fn sync(&mut self) -> Result<(), HostError> {
        Ok(())
    }
}

fn identity(cluster: &str, node: &str, epoch: &str) -> Result<Identity, JsValue> {
    Ok(Identity {
        cluster: ClusterId(
            unhex::<32>(cluster).map_err(|error| JsValue::from_str(&error.to_string()))?,
        ),
        node: NodeId(unhex::<32>(node).map_err(|error| JsValue::from_str(&error.to_string()))?),
        epoch: LogEpoch(unhex::<32>(epoch).map_err(|error| JsValue::from_str(&error.to_string()))?),
    })
}

fn signer(seed: &str) -> Result<MembershipSigner, JsValue> {
    let seed = unhex::<32>(seed).map_err(|error| JsValue::from_str(&error.to_string()))?;
    Ok(MembershipSigner::from_bytes(&seed))
}

fn response(status: u16, body: Vec<u8>) -> Result<JsValue, JsValue> {
    let object = Object::new();
    Reflect::set(
        &object,
        &JsValue::from_str("status"),
        &JsValue::from_f64(status as f64),
    )?;
    Reflect::set(
        &object,
        &JsValue::from_str("body"),
        &Uint8Array::from(body.as_slice()).into(),
    )?;
    Ok(object.into())
}

pub(crate) fn open(
    handle: &JsValue,
    cluster: &str,
    node: &str,
    epoch: &str,
    schema_token: &str,
) -> Result<(WorkerStore<DoSqlHost>, Identity), JsValue> {
    let identity = identity(cluster, node, epoch)?;
    let mut caches = SCHEMA_CACHES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = schema_cache(&mut caches, schema_token);
    match WorkerStore::open_cached(DoSqlHost::new(handle.clone()), identity, cache) {
        Ok(store) => Ok((store, identity)),
        Err(error) => {
            // A failed open (including IdentityMismatch) drops the token entry so
            // the next request re-probes from a clean cache.
            if let Some(index) = caches.iter().position(|(key, _)| key == schema_token) {
                caches.remove(index);
            }
            Err(JsValue::from_str(&format!("open node store: {error}")))
        }
    }
}

const MAX_SCHEMA_CACHES: usize = 8;

/// Bounded per-DO-activation cache keyed by the host-provided schema token.
/// The host gives each Node constructor a fresh token and rotates it on
/// identity change or a failed call, so stale entries cannot hide a repair.
static SCHEMA_CACHES: Mutex<Vec<(String, StoreCache)>> = Mutex::new(Vec::new());

fn schema_cache<'a>(caches: &'a mut Vec<(String, StoreCache)>, token: &str) -> &'a mut StoreCache {
    if let Some(index) = caches.iter().position(|(key, _)| key == token) {
        if index + 1 != caches.len() {
            let entry = caches.remove(index);
            caches.push(entry);
        }
    } else {
        if caches.len() >= MAX_SCHEMA_CACHES {
            caches.remove(0);
        }
        caches.push((token.to_owned(), StoreCache::new()));
    }
    &mut caches.last_mut().expect("cache entry was just pushed").1
}

/// Entropy from the runtime, adapted to the node error type.
fn entropy() -> Result<[u8; 32], NodeError> {
    let bytes = random_bytes().map_err(|_| NodeError::Entropy("host randomness".into()))?;
    if bytes.length() < 32 {
        return Err(NodeError::Entropy("short host randomness".into()));
    }
    let mut out = [0u8; 32];
    bytes.slice(0, 32).copy_to(&mut out);
    Ok(out)
}

/// Phase one of the exchange: authenticate, authorize, then issue a challenge or
/// consume the exchange proof. A consumed proof returns `{ pending: true,
/// signing_key }`; the host must complete its durability flush and then call
/// `peer_dispatch` with the same request.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)] // flat wasm boundary; each argument is a host-supplied scalar
pub fn peer_begin(
    handle: JsValue,
    cluster: &str,
    node: &str,
    epoch: &str,
    seed: &str,
    origin: &str,
    path: &str,
    host: &str,
    has_origin: bool,
    now_micros: f64,
    body: &[u8],
    schema_token: &str,
) -> Result<JsValue, JsValue> {
    if path != CHALLENGE_PATH && path != EXCHANGE_PATH {
        return peer_response(400, Vec::new(), false, false);
    }
    if body.len() > MAX_FRAME_BYTES {
        return peer_response(413, Vec::new(), false, false);
    }
    let Ok(frame) = Frame::decode(body) else {
        return peer_response(400, Vec::new(), false, false);
    };
    // Cheap cluster/audience/origin checks before touching storage, so an
    // unauthenticated flood never opens the node store.
    let local = identity(cluster, node, epoch)?;
    let config = Config {
        origin: origin.to_owned(),
    };
    if https_peer::check_common(&frame, local, &config.origin).is_err() {
        return peer_response(400, Vec::new(), false, false);
    }
    let (mut store, identity) = open(&handle, cluster, node, epoch, schema_token)?;
    let signer = signer(seed)?;
    let context = HostContext {
        signer: &signer,
        config: &config,
        local: identity,
        now: now_micros as i64,
    };
    let mut challenges = WorkerChallenges::new(DoKv {
        handle: handle.clone(),
    });
    let outcome = entry::begin(
        &mut store,
        &mut challenges,
        &context,
        Request {
            method: "POST",
            path,
            host: Some(host),
            has_origin,
            body,
        },
        &mut entropy,
    );
    match outcome {
        entry::Outcome::Response(result) => {
            peer_response(result.status, result.body, result.data, result.wrote)
        }
        entry::Outcome::Pending { signing_key } => {
            let object = Object::new();
            Reflect::set(&object, &JsValue::from_str("pending"), &JsValue::TRUE)?;
            Reflect::set(
                &object,
                &JsValue::from_str("signing_key"),
                &JsValue::from_str(&hex(&signing_key)),
            )?;
            Ok(object.into())
        }
    }
}

/// Phase two of the exchange: run the node handler whose challenge `peer_begin`
/// consumed, and sign the response. Called only after the host's durability gate.
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)] // flat wasm boundary; each argument is a host-supplied scalar
pub fn peer_dispatch(
    handle: JsValue,
    cluster: &str,
    node: &str,
    epoch: &str,
    seed: &str,
    origin: &str,
    path: &str,
    host: &str,
    has_origin: bool,
    now_micros: f64,
    body: &[u8],
    signing_key: &str,
    schema_token: &str,
) -> Result<JsValue, JsValue> {
    if path != EXCHANGE_PATH {
        return peer_response(400, Vec::new(), false, false);
    }
    let (mut store, identity) = open(&handle, cluster, node, epoch, schema_token)?;
    let initialized = store.initialized();
    let signer = signer(seed)?;
    let config = Config {
        origin: origin.to_owned(),
    };
    let context = HostContext {
        signer: &signer,
        config: &config,
        local: identity,
        now: now_micros as i64,
    };
    let signing_key =
        unhex::<32>(signing_key).map_err(|error| JsValue::from_str(&error.to_string()))?;
    let result = entry::dispatch(
        &mut store,
        &context,
        Request {
            method: "POST",
            path,
            host: Some(host),
            has_origin,
            body,
        },
        signing_key,
    );
    peer_response(
        result.status,
        result.body,
        result.data,
        result.wrote || initialized,
    )
}

fn peer_response(status: u16, body: Vec<u8>, data: bool, wrote: bool) -> Result<JsValue, JsValue> {
    let object = response(status, body)?;
    Reflect::set(&object, &JsValue::from_str("pending"), &JsValue::FALSE)?;
    Reflect::set(
        &object,
        &JsValue::from_str("data"),
        &JsValue::from_bool(data),
    )?;
    Reflect::set(
        &object,
        &JsValue::from_str("wrote"),
        &JsValue::from_bool(wrote),
    )?;
    Ok(object)
}

/// Reclaims attachment staging rows abandoned by a peer that never sent the
/// final chunk. Called by the host once per Durable Object activation.
#[wasm_bindgen]
pub fn reclaim_staging(
    handle: JsValue,
    cluster: &str,
    node: &str,
    epoch: &str,
    schema_token: &str,
) -> Result<JsValue, JsValue> {
    let (mut store, _) = open(&handle, cluster, node, epoch, schema_token)?;
    store
        .reclaim_staging()
        .map_err(|error| JsValue::from_str(&format!("reclaim staging: {error}")))?;
    Ok(JsValue::UNDEFINED)
}

#[wasm_bindgen]
#[allow(clippy::too_many_arguments)] // flat wasm boundary; tokens are passed explicitly
pub fn admin_handle(
    handle: JsValue,
    cluster: &str,
    node: &str,
    epoch: &str,
    seed: &str,
    origin: &str,
    now_micros: f64,
    operation: &str,
    expected_token: &str,
    provided_token: &str,
    schema_token: &str,
) -> Result<JsValue, JsValue> {
    if !crate::bearer_matches(
        if provided_token.is_empty() {
            None
        } else {
            Some(provided_token)
        },
        expected_token,
    ) {
        let unauthorized = admin::Response::unauthorized();
        return response(unauthorized.status, unauthorized.body);
    }
    // Authenticate before opening the store: an unauthenticated request must not
    // create the schema or advance the durable identity.
    let (mut store, _) = open(&handle, cluster, node, epoch, schema_token)?;
    if operation == "registration-code" {
        let signer = signer(seed)?;
        let value = store
            .transaction(|tx| admin::registration_code(tx, origin, &signer.public_key()))
            .map_err(|error| JsValue::from_str(&format!("registration: {error}")))?;
        let body = serde_json::to_vec(&value)
            .map_err(|error| JsValue::from_str(&format!("registration: {error}")))?;
        return response(200, body);
    }
    if operation == "reset-transport" {
        // The only recovery path for a durable clock high-water that is ahead of
        // the platform clock. Fences every outstanding challenge.
        let mut challenges = WorkerChallenges::new(DoKv {
            handle: handle.clone(),
        });
        let mut random = || entropy();
        let generation = challenges
            .challenge_transaction(|tx| tx.reset_generation(&mut random))
            .map_err(|error| JsValue::from_str(&format!("reset transport: {error}")))?;
        let body = serde_json::to_vec(&serde_json::json!({
            "reset": true,
            "generation": hex(&generation),
        }))
        .map_err(|error| JsValue::from_str(&format!("reset transport: {error}")))?;
        return response(200, body);
    }
    let result = admin::handle(operation, &mut store, origin, now_micros as i64);
    response(result.status, result.body)
}

#[derive(Deserialize)]
struct MemberJson {
    node: String,
    signing_key: String,
    binding: BindingJson,
    endpoint: String,
}

#[derive(Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
enum BindingJson {
    Https { certificate: String },
    Iroh { endpoint_id: String },
    SignedHttps { key: String },
}

#[derive(Deserialize)]
struct ManifestJson {
    own: MemberJson,
    root: String,
    evidence: Vec<String>,
    contacts: Vec<MemberJson>,
}

fn member(json: &MemberJson) -> Result<harmion_protocol::membership::Member, JsValue> {
    let binding = match &json.binding {
        BindingJson::Https { certificate } => harmion_protocol::membership::Binding::Https(
            // The HMC binding codec and native provisioning bound this at 64 KiB.
            unhex_bytes(certificate, harmion_node::membership::MAX_CERTIFICATE_BYTES)
                .map_err(|error| JsValue::from_str(&error.to_string()))?,
        ),
        BindingJson::Iroh { endpoint_id } => harmion_protocol::membership::Binding::Iroh(
            unhex::<32>(endpoint_id).map_err(|error| JsValue::from_str(&error.to_string()))?,
        ),
        BindingJson::SignedHttps { key } => harmion_protocol::membership::Binding::SignedHttps(
            unhex::<32>(key).map_err(|error| JsValue::from_str(&error.to_string()))?,
        ),
    };
    Ok(harmion_protocol::membership::Member {
        node: NodeId(
            unhex::<32>(&json.node).map_err(|error| JsValue::from_str(&error.to_string()))?,
        ),
        signing_key: unhex::<32>(&json.signing_key)
            .map_err(|error| JsValue::from_str(&error.to_string()))?,
        binding,
        endpoint: json.endpoint.clone(),
    })
}

fn certificate(hex: &str) -> Result<Certificate, JsValue> {
    // Matches `Certificate::from_bytes`, so a manifest native accepts is parsed
    // here too; the shared provisioning validation still applies its own bounds.
    let bytes = unhex_bytes(hex, harmion_protocol::membership::MAX_CERTIFICATE_BYTES)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    Certificate::from_bytes(&bytes).map_err(|error| JsValue::from_str(&error.to_string()))
}

/// Host-only, deployment-time provisioning. The host must not route this to the
/// public network, and must call it at most once with a bootstrap credential.
#[wasm_bindgen]
pub fn provision(
    handle: JsValue,
    cluster: &str,
    node: &str,
    epoch: &str,
    seed: &str,
    manifest_json: &str,
    schema_token: &str,
) -> Result<JsValue, JsValue> {
    let (mut store, _) = open(&handle, cluster, node, epoch, schema_token)?;
    let signer = signer(seed)?;
    let manifest: ManifestJson = serde_json::from_str(manifest_json)
        .map_err(|error| JsValue::from_str(&format!("manifest: {error}")))?;
    let own = member(&manifest.own)?;
    let root = certificate(&manifest.root)?;
    let evidence = manifest
        .evidence
        .iter()
        .map(|hex| certificate(hex))
        .collect::<Result<Vec<_>, _>>()?;
    let contacts = manifest
        .contacts
        .iter()
        .map(member)
        .collect::<Result<Vec<_>, _>>()?;
    provisioning::provision(
        &mut store,
        &signer,
        &Manifest {
            own,
            root,
            evidence: &evidence,
            contacts: &contacts,
        },
    )
    .map_err(|error| JsValue::from_str(&format!("provision: {error}")))?;
    Ok(JsValue::TRUE)
}
