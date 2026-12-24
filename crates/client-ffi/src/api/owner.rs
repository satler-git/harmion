use super::*;

fn token_call(info_json: &str, client_id: &str, code_or_refresh: &str, exchange: bool) -> String {
    let info: ConnectionInfo = match serde_json::from_str(info_json) {
        Ok(info) => info,
        Err(_) => {
            return error_reply(
                "invalid_connection",
                "connection must be ConnectionInfo JSON",
            );
        }
    };
    let client = match Client::anonymous(info) {
        Ok(client) => client,
        Err(error) => return failure(&error),
    };
    let tokio = match runtime() {
        Ok(runtime) => runtime,
        Err(message) => return error_reply("io", message),
    };
    let result = if exchange {
        tokio.block_on(client.token_exchange(client_id, code_or_refresh))
    } else {
        tokio.block_on(client.token_refresh(client_id, code_or_refresh))
    };
    match result {
        Ok(tokens) => ok(json!({
            "access_token": tokens.access_token,
            "refresh_token": tokens.refresh_token,
            "expires_in": tokens.expires_in,
            "scope": tokens.scope,
        })),
        Err(error) => failure(&error),
    }
}

/// Exchange a single-use connection code at the local token endpoint.
pub fn token_exchange(info_json: &str, client_id: &str, code: &str) -> String {
    token_call(info_json, client_id, code, true)
}

/// Refresh with rotation against the local token endpoint.
pub fn token_refresh(info_json: &str, client_id: &str, refresh_token: &str) -> String {
    token_call(info_json, client_id, refresh_token, false)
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
