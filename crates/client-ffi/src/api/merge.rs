use super::*;

/// Management view (Manage edit token) used for three-way merge.
pub fn inspect(handle: u64, content_hex: &str) -> String {
    let content: [u8; 32] = match unhex(content_hex) {
        Ok(content) => content,
        Err(_) => return error_reply("invalid_content_id", "content id must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call("inspect", &content))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

/// Returns the conflict view (edit token and candidate groups) for a content.
pub fn conflicts(handle: u64, content_hex: &str) -> String {
    let content: [u8; 32] = match unhex(content_hex) {
        Ok(content) => content,
        Err(_) => return error_reply("invalid_content_id", "content id must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.call("conflicts", &content))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

fn merge_request(
    content_hex: &str,
    token_hex: &str,
    left_hex: &str,
    right_hex: &str,
    base_hex: &str,
) -> Result<harmion_protocol::resolution::MergeInputRequest, String> {
    let content = unhex::<32>(content_hex).map_err(|_| "content id must be 32 hex bytes")?;
    let token =
        unhex_bytes(token_hex, MAX_EDIT_TOKEN_BYTES).map_err(|_| "token must be hexadecimal")?;
    if token.len() != 32 {
        return Err("merge token must be 32 hex bytes".to_owned());
    }
    let left = unhex::<32>(left_hex).map_err(|_| "left version must be 32 hex bytes")?;
    let right = unhex::<32>(right_hex).map_err(|_| "right version must be 32 hex bytes")?;
    let part = if base_hex.trim().is_empty() {
        harmion_protocol::resolution::MergePart::Base(None)
    } else {
        let base = unhex::<32>(base_hex).map_err(|_| "base version must be 32 hex bytes")?;
        harmion_protocol::resolution::MergePart::Base(Some(harmion_domain::UpdateId(base)))
    };
    Ok(harmion_protocol::resolution::MergeInputRequest {
        content: harmion_domain::ContentId(content),
        token: harmion_protocol::EditToken(token),
        left: harmion_domain::UpdateId(left),
        right: harmion_domain::UpdateId(right),
        part,
    })
}

pub fn merge_input(
    handle: u64,
    content_hex: &str,
    token_hex: &str,
    left_hex: &str,
    right_hex: &str,
    base_hex: &str,
) -> String {
    let request = match merge_request(content_hex, token_hex, left_hex, right_hex, base_hex) {
        Ok(request) => request,
        Err(message) => return error_reply("invalid_request", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.merge_input(request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn merge_plan(
    handle: u64,
    content_hex: &str,
    token_hex: &str,
    left_hex: &str,
    right_hex: &str,
    base_hex: &str,
) -> String {
    let request = match merge_request(content_hex, token_hex, left_hex, right_hex, base_hex) {
        Ok(request) => request,
        Err(message) => return error_reply("invalid_request", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.merge_plan(request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}
