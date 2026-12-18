use super::*;

/// Exchange a refresh token against the node's OAuth origin.
pub fn oauth_refresh(origin: &str, root_hex: &str, client_id: &str, refresh_token: &str) -> String {
    let root = match unhex_bytes(root_hex, 65536) {
        Ok(root) => root,
        Err(_) => return error_reply("invalid_root", "root must be hex"),
    };
    let client = match OAuthTokenClient::new(origin, &root) {
        Ok(client) => client,
        Err(error) => return failure(&error),
    };
    let tokio = match runtime() {
        Ok(runtime) => runtime,
        Err(message) => return error_reply("io", message),
    };
    match tokio.block_on(client.refresh(client_id, refresh_token)) {
        Ok(tokens) => ok(json!({
            "access_token": tokens.access_token,
            "refresh_token": tokens.refresh_token,
            "expires_in": tokens.expires_in,
            "scope": tokens.scope,
        })),
        Err(error) => failure(&error),
    }
}

/// Random bytes for request ids, PKCE verifiers and connection ids.
pub fn random_hex(bytes: u32) -> String {
    let bytes = bytes.clamp(1, 64) as usize;
    let mut output = Vec::with_capacity(bytes);
    while output.len() < bytes {
        match harmion_client::random_id() {
            Ok(random) => output.extend_from_slice(&random),
            Err(_) => return error_reply("entropy", "random source unavailable"),
        }
    }
    output.truncate(bytes);
    ok(json!({"hex": harmion_protocol::hex(&output)}))
}

/// Requests an owner challenge for an operation. `target` and `session` are
/// optional 32-byte hex ids; the body is hex. The returned statement is what the
/// owner signs.
pub fn owner_challenge(
    handle: u64,
    operation: &str,
    target_hex: &str,
    body_hex: &str,
    session_hex: &str,
) -> String {
    let body = match unhex_bytes(body_hex, 1024 * 1024) {
        Ok(body) => body,
        Err(_) => return error_reply("invalid_body", "body must be hex"),
    };
    let target = match parse_optional_id(target_hex) {
        Ok(target) => target,
        Err(_) => return error_reply("invalid_id", "target must be 32 hex bytes or empty"),
    };
    let session = match parse_optional_id(session_hex) {
        Ok(session) => session,
        Err(_) => return error_reply("invalid_id", "session must be 32 hex bytes or empty"),
    };
    let mut request = serde_json::Map::new();
    request.insert("operation".into(), json!(operation));
    if let Some(target) = target {
        request.insert("target".into(), json!(harmion_protocol::hex(&target)));
    }
    request.insert(
        "args_sha256".into(),
        json!(harmion_protocol::hex(&harmion_protocol::owner::args_hash(
            &body
        ))),
    );
    if let Some(session) = session {
        request.insert("session".into(), json!(harmion_protocol::hex(&session)));
    }
    let request = match serde_json::to_vec(&Value::Object(request)) {
        Ok(request) => request,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call("owner-challenge", &request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

/// Calls an operation with an owner assertion (armored SSHSIG).
pub fn call_with_owner(
    handle: u64,
    operation: &str,
    body_hex: &str,
    challenge_hex: &str,
    signature_pem: &str,
) -> String {
    let body = match unhex_bytes(body_hex, 1024 * 1024) {
        Ok(body) => body,
        Err(_) => return error_reply("invalid_body", "body must be hex"),
    };
    let challenge: [u8; 32] = match unhex(challenge_hex) {
        Ok(challenge) => challenge,
        Err(_) => return error_reply("invalid_challenge", "challenge must be 32 hex bytes"),
    };
    if signature_pem.is_empty()
        || signature_pem.len() > harmion_protocol::owner::MAX_SSH_SIGNATURE_BYTES
    {
        return error_reply("invalid_signature", "signature must be an armored SSHSIG");
    }
    let assertion = harmion_client::OwnerAssertion {
        challenge,
        signature: signature_pem.as_bytes().to_vec(),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call_with(operation, &body, Some(&assertion)))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}
