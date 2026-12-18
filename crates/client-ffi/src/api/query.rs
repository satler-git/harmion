use super::*;

pub fn save(handle: u64, request_json: &str) -> String {
    let request = match spec::save_request(request_json) {
        Ok(request) => request,
        Err(message) => return error_reply("invalid_request", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.save(&request))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn get(handle: u64, content_hex: &str) -> String {
    let content: [u8; 32] = match unhex(content_hex) {
        Ok(content) => content,
        Err(_) => return error_reply("invalid_content_id", "content id must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.get(ContentId(content)))
            .map_err(|error| failure(&error))
    }) {
        Ok(value) => ok(json!({"response": value})),
        Err(reply) => reply,
    }
}

pub fn query(handle: u64, condition_json: &str, limit: u32) -> String {
    let condition = match spec::condition_from_str(condition_json) {
        Ok(condition) => condition,
        Err(message) => return error_reply("invalid_condition", message),
    };
    let limit = limit.clamp(1, 32);
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.query(condition, limit))
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => ok(json!({
            "items": page.items,
            "next": page.next.map(|cursor| harmion_protocol::hex(&cursor.0)),
        })),
        Err(reply) => reply,
    }
}

pub fn query_next(handle: u64, cursor_hex: &str, limit: u32) -> String {
    let cursor = match unhex::<32>(cursor_hex) {
        Ok(cursor) => QueryCursor(cursor),
        Err(_) => return error_reply("invalid_cursor", "cursor must be 32 hex bytes"),
    };
    let limit = limit.clamp(1, 32);
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.query_next(cursor, limit))
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => ok(json!({
            "items": page.items,
            "next": page.next.map(|cursor| harmion_protocol::hex(&cursor.0)),
        })),
        Err(reply) => reply,
    }
}

pub(crate) fn search_fields(fields_json: &str) -> Result<Option<Vec<SearchField>>, String> {
    if fields_json.trim().is_empty() || fields_json.trim() == "null" {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(fields_json).map_err(|error| error.to_string())?;
    let array = value
        .as_array()
        .ok_or_else(|| "fields must be an array".to_owned())?;
    if array.is_empty() {
        return Ok(None);
    }
    let mut fields = Vec::with_capacity(array.len());
    for value in array {
        match value.get("type").and_then(Value::as_str) {
            Some("body") => fields.push(SearchField::Body),
            Some("attribute") => {
                let namespace = value
                    .get("namespace")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "attribute field is missing namespace".to_owned())?;
                let key = value
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "attribute field is missing key".to_owned())?;
                fields.push(SearchField::Attribute {
                    namespace: namespace.to_owned(),
                    key: key.to_owned(),
                });
            }
            _ => return Err("unknown search field type".to_owned()),
        }
    }
    Ok(Some(fields))
}

fn search_field_json(field: &SearchField) -> Value {
    match field {
        SearchField::Body => json!({"type": "body"}),
        SearchField::Attribute { namespace, key } => {
            json!({"type": "attribute", "namespace": namespace, "key": key})
        }
    }
}

fn search_item_json(item: &SearchItem) -> Value {
    json!({
        "id": hex(&item.id.0),
        "fields": item.fields.iter().map(|field| json!({
            "field": search_field_json(&field.field),
            "matched": field.matched,
            "excerpt": field.excerpt,
        })).collect::<Vec<_>>(),
    })
}

fn search_reply(page: SearchPage) -> String {
    let source = match page.source {
        harmion_protocol::search::SearchSource::Node => "node",
    };
    let coverage = match page.coverage {
        harmion_protocol::search::SearchCoverage::All => "all",
    };
    let semantic = match page.semantic {
        harmion_protocol::search::SearchSemanticState::Unavailable => "unavailable",
        harmion_protocol::search::SearchSemanticState::Building => "building",
        harmion_protocol::search::SearchSemanticState::Ready => "ready",
    };
    ok(json!({
        "items": page.items.iter().map(search_item_json).collect::<Vec<_>>(),
        "next": page.next.map(|cursor| hex(&cursor.0)),
        "source": source,
        "coverage": coverage,
        "semantic": semantic,
    }))
}

pub fn search(
    handle: u64,
    text: &str,
    fields_json: &str,
    condition_json: &str,
    limit: u32,
) -> String {
    if !(1..=32).contains(&limit) {
        return error_reply("invalid_request", "search limit must be between 1 and 32");
    }
    let fields = match search_fields(fields_json) {
        Ok(fields) => fields,
        Err(message) => return error_reply("invalid_request", message),
    };
    let condition = match spec::condition_from_str(condition_json) {
        Ok(condition) => condition,
        Err(message) => return error_reply("invalid_condition", message),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(
                client
                    .client
                    .search(text, fields.as_deref(), condition, limit),
            )
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => search_reply(page),
        Err(reply) => reply,
    }
}

pub fn search_next(handle: u64, cursor_hex: &str, limit: u32) -> String {
    if !(1..=32).contains(&limit) {
        return error_reply("invalid_request", "search limit must be between 1 and 32");
    }
    let cursor = match unhex::<32>(cursor_hex) {
        Ok(cursor) => harmion_protocol::search::SearchCursor(cursor),
        Err(_) => return error_reply("invalid_cursor", "cursor must be 32 hex bytes"),
    };
    match with_client(handle, |client| {
        client
            .tokio
            .block_on(client.client.search_next(cursor, limit))
            .map_err(|error| failure(&error))
    }) {
        Ok(page) => search_reply(page),
        Err(reply) => reply,
    }
}
