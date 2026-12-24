use super::*;

/// Connects with a credential (hex 32 bytes) to one loopback App API endpoint.
pub fn connect(info: &str, credential_hex: &str) -> String {
    connect_inner(info, credential_hex, None)
}

/// Connects under an explicit app principal so cache writes can be checked
/// against the same client handle.
pub fn connect_with_client(info: &str, credential_hex: &str, client_id: &str) -> String {
    connect_inner(info, credential_hex, Some(client_id))
}

fn connect_inner(info: &str, credential_hex: &str, client_id: Option<&str>) -> String {
    let info: ConnectionInfo = match serde_json::from_str(info) {
        Ok(info) => info,
        Err(error) => return error_reply("invalid_connection", error.to_string()),
    };
    let credential: [u8; 32] = match unhex(credential_hex) {
        Ok(credential) => credential,
        Err(_) => return error_reply("invalid_credential", "credential must be 32 hex bytes"),
    };
    let principal = match client_id {
        Some(client_id) => {
            match CachePrincipal::new(info.cluster_id.clone(), info.node_id.clone(), client_id) {
                Ok(principal) => Some(principal),
                Err(error) => return failure(&error),
            }
        }
        None => None,
    };
    let client = match Client::new(info, credential) {
        Ok(client) => client.with_token_format(harmion_protocol::TokenFormat::V2),
        Err(error) => return failure(&error),
    };
    let tokio = match runtime() {
        Ok(runtime) => runtime,
        Err(message) => return error_reply("io", message),
    };
    let handle = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
    if !register_client(handle, tokio, client, principal) {
        return error_reply("too_many_handles", "client handle limit reached");
    }
    ok(json!({"handle": handle}))
}

/// Insert a new handle unless the table is at its limit. The limit is a safety
/// net against a host that never calls `close`, not a protocol limit.
fn register_client(
    handle: u64,
    tokio: tokio::runtime::Runtime,
    client: Client,
    principal: Option<CachePrincipal>,
) -> bool {
    let mut clients = CLIENTS.lock().expect("client registry");
    if at_client_capacity(clients.len()) {
        return false;
    }
    clients.insert(
        handle,
        Arc::new(ClientHandle {
            tokio,
            client,
            subscriptions: Mutex::new(SubscriptionRegistry::default()),
            next_subscription: AtomicU64::new(1),
            principal,
        }),
    );
    true
}

/// Unauthenticated client for connect-start/status/complete.
pub fn anonymous(info: &str) -> String {
    let info: ConnectionInfo = match serde_json::from_str(info) {
        Ok(info) => info,
        Err(error) => return error_reply("invalid_connection", error.to_string()),
    };
    let client = match Client::anonymous(info) {
        Ok(client) => client,
        Err(error) => return failure(&error),
    };
    let tokio = match runtime() {
        Ok(runtime) => runtime,
        Err(message) => return error_reply("io", message),
    };
    let handle = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
    if !register_client(handle, tokio, client, None) {
        return error_reply("too_many_handles", "client handle limit reached");
    }
    ok(json!({"handle": handle}))
}

pub fn close(handle: u64) -> String {
    match CLIENTS.lock().expect("client registry").remove(&handle) {
        Some(_) => ok(json!({"closed": true})),
        None => ok(json!({"closed": false})),
    }
}

/// Escape hatch for App API operations that are not wrapped individually. The
/// body is raw canonical bytes; the response is JSON.
pub fn call_raw(handle: u64, operation: &str, body_hex: &str) -> String {
    let body = match unhex_bytes(body_hex, 1024 * 1024) {
        Ok(body) => body,
        Err(_) => return error_reply("invalid_body", "body must be hex"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call(operation, &body))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

/// Freeze the canonical HBS bytes before the app journals or sends the operation.
pub fn encode_batch(requests_json: &str) -> String {
    use harmion_protocol::batch::{
        BatchOperation, MAX_BATCH_OPERATIONS, SaveBatch, encode_save_batch,
    };
    let encode = || -> Result<_, String> {
        let requests: Vec<String> =
            serde_json::from_str(requests_json).map_err(|e| e.to_string())?;
        if !(1..=MAX_BATCH_OPERATIONS).contains(&requests.len()) {
            return Err("invalid batch count".into());
        }
        let mut operations = Vec::with_capacity(requests.len());
        let mut id = None;
        for json in requests {
            let request = spec::save_request(&json)?;
            id.get_or_insert(request.request_id);
            operations.push(BatchOperation {
                content_id: request.content_id,
                command: request.command,
            });
        }
        encode_save_batch(&SaveBatch {
            request_id: id.ok_or("empty batch")?,
            operations,
        })
        .map_err(|e| e.to_string())
    };
    match encode() {
        Ok(bytes) => ok(json!({"hex":harmion_protocol::hex(&bytes)})),
        Err(e) => error_reply("invalid_request", e),
    }
}
