use super::*;

pub fn prepare_original(handle: u64, id: &str, name: &str, media: &str, data: &[u8]) -> String {
    let Ok(id) = unhex::<32>(id) else {
        return error_reply("invalid_content_id", "invalid content id");
    };
    if data.len() > harmion_protocol::MAX_ORIGINAL_BYTES || name.len() > 1024 || media.len() > 128 {
        return error_reply("too_large", "attachment exceeds limit");
    }
    let mut body = Vec::with_capacity(36 + name.len() + media.len() + data.len());
    body.extend(id);
    body.extend((name.len() as u16).to_be_bytes());
    body.extend((media.len() as u16).to_be_bytes());
    body.extend(name.as_bytes());
    body.extend(media.as_bytes());
    body.extend(data);
    match with_client(handle, |c| {
        c.tokio
            .block_on(c.client.call("original-prepare", &body))
            .map_err(|e| failure(&e))
    }) {
        Ok(response) => ok(json!({"response":response})),
        Err(error) => error,
    }
}
pub fn read_original(handle: u64, id: &str) -> Result<Vec<u8>, String> {
    let id =
        ContentId(unhex(id).map_err(|_| error_reply("invalid_content_id", "invalid content id"))?);
    with_client(handle, |c| {
        c.tokio
            .block_on(c.client.open_original(id))
            .map_err(|e| failure(&e))
    })
}

pub fn save_originals(handle: u64, json_request: &str, descriptors: &str) -> String {
    let build = || -> Result<Vec<u8>, ()> {
        let save = spec::save_request(json_request).map_err(|_| ())?;
        let desc: Vec<&str> = descriptors.split(',').collect();
        if !(1..=128).contains(&desc.len()) {
            return Err(());
        }
        let mut body = (desc.len() as u16).to_be_bytes().to_vec();
        for item in desc {
            let bytes = unhex_bytes(item, 8192).map_err(|_| ())?;
            body.extend((bytes.len() as u32).to_be_bytes());
            body.extend(bytes);
        }
        body.extend(harmion_protocol::encode_save_request(&save).map_err(|_| ())?);
        Ok(body)
    };
    let Ok(body) = build() else {
        return error_reply("invalid_request", "invalid original batch");
    };
    match with_client(handle, |c| {
        c.tokio
            .block_on(c.client.call("original-commit", &body))
            .map_err(|e| failure(&e))
    }) {
        Ok(response) => ok(json!({"response":response})),
        Err(err) => err,
    }
}
