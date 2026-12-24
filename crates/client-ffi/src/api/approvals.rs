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
