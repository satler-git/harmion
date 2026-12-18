use super::*;

pub fn connect_start(handle: u64, offer_json: &str) -> String {
    let offer: ConnectionOffer = match serde_json::from_str(offer_json) {
        Ok(offer) => offer,
        Err(error) => return error_reply("invalid_offer", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_start(&offer))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_status(handle: u64, request_json: &str) -> String {
    let request: ConnectionStatusRequest = match serde_json::from_str(request_json) {
        Ok(request) => request,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_status(&request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_complete(handle: u64, request_json: &str) -> String {
    let request: ConnectionCompleteRequest = match serde_json::from_str(request_json) {
        Ok(request) => request,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_complete(&request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_list(handle: u64) -> String {
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_list())
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn connect_approve(handle: u64, approval_json: &str) -> String {
    let approval: ConnectionApproval = match serde_json::from_str(approval_json) {
        Ok(approval) => approval,
        Err(error) => return error_reply("invalid_request", error.to_string()),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.connect_approve(&approval))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn sync_status(handle: u64, update_hex: &str) -> String {
    let update = if update_hex.trim().is_empty() {
        None
    } else {
        match unhex::<32>(update_hex) {
            Ok(update) => Some(harmion_protocol::domain::UpdateId(update)),
            Err(_) => return error_reply("invalid_update_id", "update id must be 32 hex bytes"),
        }
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.sync_status(update))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => match serde_json::to_value(value) {
            Ok(value) => ok(json!({"response": value})),
            Err(error) => error_reply("serialize", error.to_string()),
        },
        Err(reply) => reply,
    }
}
