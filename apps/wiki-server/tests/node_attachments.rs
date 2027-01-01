mod common;

use base64::Engine as _;
use common::*;
use serde_json::{Value as Json, json};

#[test]
fn node_backend_round_trips_imported_and_new_attachments_and_reports_errors() {
    let root = temp_root("main");
    let node_dir = root.join("node");
    let fake = FakeNode::start("node");
    write_node_credentials(&node_dir, &fake.socket);

    let imported_id = "aa".repeat(32);
    let imported_png = tiny_png(4, 3);
    fake.add_imported_attachment(&imported_id, "Pasted image.png", &imported_png);
    let missing_id = "bb".repeat(32);
    let absent_original = tiny_png(2, 2);
    fake.add_attachment_without_original(&missing_id, "missing.png", &absent_original);

    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();

    // The imported attachment is read from the node with its MIME metadata.
    let got = ok(&socket, "attachment_get", json!({ "id": imported_id }));
    assert_eq!(got["media_type"], "image/png");
    assert_eq!(got["name"], "Pasted image.png");
    assert_eq!(
        got["data"].as_str().unwrap(),
        base64::engine::general_purpose::STANDARD.encode(&imported_png)
    );

    // The workspace maps the imported Content to an attachment title.
    let workspace = ok(&socket, "workspace", json!({ "id": imported_id }));
    assert_eq!(workspace["page"]["type"], "attachment");
    assert_eq!(workspace["page"]["title"], "Pasted image.png");

    // New uploads use original-prepare + save and return local-contract metadata.
    let new_png = tiny_png(6, 4);
    let created = ok(
        &socket,
        "attachment_put",
        json!({
            "name": "new.png",
            "media_type": "image/png",
            "data": base64::engine::general_purpose::STANDARD.encode(&new_png),
        }),
    );
    let created_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["type"], "attachment");
    assert_eq!(created["title"], "new.png");
    let attribute = |key: &str| {
        created["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|attribute| attribute["namespace"] == "attachment" && attribute["key"] == key)
            .map(|attribute| attribute["value"].clone())
            .unwrap_or_else(|| panic!("missing attachment.{key}"))
    };
    assert_eq!(attribute("media_type"), json!("image/png"));
    assert_eq!(attribute("width"), json!(6));
    assert_eq!(attribute("height"), json!(4));
    assert_eq!(attribute("hash"), json!(sha256_hex(&new_png)));

    let fetched = ok(&socket, "attachment_get", json!({ "id": created_id }));
    assert_eq!(
        fetched["data"].as_str().unwrap(),
        base64::engine::general_purpose::STANDARD.encode(&new_png)
    );
    assert_eq!(fetched["media_type"], "image/png");

    let gc = ok(&socket, "attachment_gc", json!({}));
    assert_eq!(gc["removed"], json!([]));
    assert_eq!(gc["backend"], "node");
    let referenced = gc["referenced"].as_array().unwrap();
    assert!(referenced.contains(&json!(sha256_hex(&imported_png))));
    assert!(referenced.contains(&json!(sha256_hex(&new_png))));

    // Missing original → 404, not an endless pending state.
    let (code, message) = error_code(&socket, "attachment_get", json!({ "id": missing_id }));
    assert_eq!(code, 404);
    assert!(message.contains("not available"), "{message}");
    let (code, _) = error_code(&socket, "attachment_get", json!({ "id": "cc".repeat(32) }));
    assert_eq!(code, 404);

    // Node backend accepts image originals only; a non-image fails clearly.
    let (code, message) = error_code(
        &socket,
        "attachment_put",
        json!({
            "name": "notes.pdf",
            "media_type": "application/pdf",
            "data": base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.7"),
        }),
    );
    assert_eq!(code, 415);
    assert!(message.contains("image attachments only"), "{message}");

    {
        let state = fake.state.lock().unwrap();
        assert!(state.prepare_calls >= 1);
        assert!(state.save_calls >= 1);
        assert!(state.open_calls >= 2);
    }
    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn node_settings_use_standalone_kind_and_resolve_key_wise() {
    let root = temp_root("settings");
    let node_dir = root.join("node");
    let fake = FakeNode::start("node-settings");
    let settings_kind = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("harmion-settings");
    write_node_credentials_with_scope(
        &node_dir,
        &fake.socket,
        &format!("read:all write:kind:{settings_kind}"),
    );
    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();
    let template_id = "aa".repeat(32);

    let initial = ok(&socket, "settings_get", json!({}));
    assert_eq!(initial["settings"]["timezone"], Json::Null);
    assert_eq!(initial["settings"]["day_start"], Json::Null);

    // Creating settings uses the standalone `harmion-settings` kind and only
    // the requested keys. The grant allows that kind without `wiki`.
    let created = ok(
        &socket,
        "settings_update",
        json!({
            "changes": {
                "harmion.timezone": "Asia/Tokyo",
                "harmion.day-start": "04:30",
                "folio.daily-template": template_id,
            },
        }),
    );
    let content = &created["content"];
    let kinds = content["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Json::as_str)
        .collect::<Vec<_>>();
    assert_eq!(kinds, ["harmion-settings"], "{content}");
    assert!(!kinds.contains(&"wiki"), "{content}");
    let setting = |result: &Json, namespace: &str, key: &str| {
        result["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| {
                entry["namespace"].as_str() == Some(namespace) && entry["key"].as_str() == Some(key)
            })
            .map(|entry| entry["value"].clone())
    };
    assert_eq!(
        setting(content, "folio", "daily-template"),
        Some(json!(template_id))
    );
    assert_eq!(
        setting(content, "harmion", "timezone"),
        Some(json!("Asia/Tokyo"))
    );
    assert_eq!(
        setting(content, "harmion", "day-start"),
        Some(json!("04:30"))
    );
    assert_eq!(
        created["settings"],
        json!({
            "timezone": "Asia/Tokyo",
            "day_start": "04:30",
            "daily_template": template_id,
            "new_page_template": null,
            "home_sort": null,
        })
    );

    // A later save changes only its requested key and keeps the other
    // attributes from the first settings Content.
    let updated = ok(
        &socket,
        "settings_update",
        json!({ "changes": { "folio.home-sort": "linked" } }),
    );
    let content = &updated["content"];
    assert_eq!(content["id"], created["content"]["id"]);
    assert_eq!(
        setting(content, "folio", "daily-template"),
        Some(json!(template_id))
    );
    assert_eq!(
        setting(content, "folio", "home-sort"),
        Some(json!("linked"))
    );
    assert_eq!(
        updated["settings"],
        json!({
            "timezone": "Asia/Tokyo",
            "day_start": "04:30",
            "daily_template": template_id,
            "new_page_template": null,
            "home_sort": "linked",
        })
    );

    // Null/empty removes a key and resolution falls back for that key only.
    let cleared = ok(
        &socket,
        "settings_update",
        json!({ "changes": { "harmion.timezone": null, "harmion.day-start": "" } }),
    );
    assert_eq!(cleared["settings"]["timezone"], Json::Null);
    assert_eq!(cleared["settings"]["day_start"], Json::Null);
    assert_eq!(
        cleared["settings"]["daily_template"],
        json!(template_id),
        "unrelated keys survive a partial update"
    );

    // Invalid schema values are rejected before touching the settings Content.
    let (code, _) = error_code(
        &socket,
        "settings_update",
        json!({ "changes": { "harmion.timezone": "Not/AZone" } }),
    );
    assert_eq!(code, 400);
    let (code, _) = error_code(
        &socket,
        "settings_update",
        json!({ "changes": { "harmion.day-start": "12:00" } }),
    );
    assert_eq!(code, 400);
    let (code, _) = error_code(
        &socket,
        "settings_update",
        json!({ "changes": { "user.daily-template": template_id } }),
    );
    assert_eq!(code, 400);

    // Settings stay out of the wiki listing and cannot be created through the
    // wiki-only page path.
    let listed = ok(&socket, "list", json!({}));
    assert!(
        !listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == created["content"]["id"]),
        "settings Content must not appear in list: {listed}"
    );
    let (code, _) = error_code(
        &socket,
        "create_page",
        json!({
            "title": "Settings",
            "body": "",
            "tags": [],
            "aliases": [],
            "kinds": ["harmion-settings"],
            "attributes": [],
        }),
    );
    assert_eq!(code, 400);

    let resolved = ok(&socket, "settings_get", json!({}));
    assert_eq!(
        resolved["settings"],
        json!({
            "timezone": null,
            "day_start": null,
            "daily_template": template_id,
            "new_page_template": null,
            "home_sort": "linked",
        })
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn node_settings_use_top_level_timestamps_for_override_and_unset() {
    let root = temp_root("settings-top-level");
    let node_dir = root.join("node");
    let fake = FakeNode::start("node-settings-top-level");
    let settings_kind = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("harmion-settings");
    write_node_credentials_with_scope(
        &node_dir,
        &fake.socket,
        &format!("read:all write:kind:{settings_kind}"),
    );
    let old_id = "11".repeat(32);
    let new_id = "22".repeat(32);
    {
        let mut state = fake.state.lock().unwrap();
        // An older Folio-created settings Content carries wiki.updated_at.
        state.contents.insert(
            old_id.clone(),
            json!({
                "id": old_id,
                "body": "",
                "kinds": ["harmion-settings"],
                "attributes": [
                    {"namespace": "wiki", "key": "updated_at", "value": "100"},
                    {"namespace": "harmion", "key": "timezone", "value": "UTC"}
                ]
            }),
        );
        // A newer CLI/Android-created settings Content has no wiki attributes;
        // only the App API view's top-level timestamp orders it.
        state.contents.insert(
            new_id.clone(),
            json!({
                "id": new_id,
                "body": "",
                "kinds": ["harmion-settings"],
                "attributes": [
                    {"namespace": "harmion", "key": "timezone", "value": "Asia/Tokyo"},
                    {"namespace": "harmion", "key": "day-start", "value": "04:00"}
                ]
            }),
        );
        state
            .timestamps
            .insert(old_id.clone(), ("100".to_owned(), "100".to_owned()));
        state
            .timestamps
            .insert(new_id.clone(), ("200".to_owned(), "200".to_owned()));
    }
    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();

    let initial = ok(&socket, "settings_get", json!({}));
    assert_eq!(initial["settings"]["timezone"], json!("Asia/Tokyo"));
    assert_eq!(initial["settings"]["day_start"], json!("04:00"));

    let updated = ok(
        &socket,
        "settings_update",
        json!({ "changes": { "harmion.timezone": "Europe/Paris" } }),
    );
    assert_eq!(
        updated["content"]["id"],
        json!(new_id),
        "the newer top-level timestamp chooses the write target"
    );
    let resolved = ok(&socket, "settings_get", json!({}));
    assert_eq!(resolved["settings"]["timezone"], json!("Europe/Paris"));
    assert_eq!(resolved["settings"]["day_start"], json!("04:00"));

    let cleared = ok(
        &socket,
        "settings_update",
        json!({ "changes": { "harmion.day-start": null } }),
    );
    assert_eq!(cleared["content"]["id"], json!(new_id));
    let resolved = ok(&socket, "settings_get", json!({}));
    assert_eq!(resolved["settings"]["timezone"], json!("Europe/Paris"));
    assert_eq!(resolved["settings"]["day_start"], Json::Null);

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn node_attachment_put_rejects_bad_descriptors_and_views_and_recovers_committed_saves() {
    let root = temp_root("recovery");
    let node_dir = root.join("node");
    let fake = FakeNode::start("recovery-node");
    write_node_credentials(&node_dir, &fake.socket);
    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();

    let png = tiny_png(8, 5);
    let data = base64::engine::general_purpose::STANDARD.encode(&png);
    let upload = |name: &str| {
        json!({
            "name": name,
            "media_type": "image/png",
            "data": data,
        })
    };
    let attribute = |content: &Json, key: &str| {
        content["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|attribute| attribute["namespace"] == "attachment" && attribute["key"] == key)
            .map(|attribute| attribute["value"].clone())
            .unwrap_or_else(|| panic!("missing attachment.{key}"))
    };

    // A descriptor that names a different Content, alters the metadata, or is
    // not a Create is rejected and never saved.
    for (behavior, check) in [
        (PrepareBehavior::WrongContentId, "descriptor_content_id"),
        (PrepareBehavior::WrongBinding, "descriptor_binding"),
        (PrepareBehavior::EditCommand, "descriptor_command"),
    ] {
        fake.state.lock().unwrap().prepare_behavior = behavior;
        let error = rpc_error(&socket, "attachment_put", upload("bad-descriptor.png"));
        assert_eq!(error["code"], 502, "{error}");
        assert_eq!(error["data"]["type"], "node_validation_failed", "{error}");
        assert_eq!(error["data"]["check"], check, "{error}");
        assert_eq!(error["data"]["retryable"], false, "{error}");
    }
    {
        let state = fake.state.lock().unwrap();
        assert_eq!(state.save_calls, 0, "no descriptor mismatch may reach save");
    }

    // A rejected save leaves only the node's preparation placeholder; the
    // recovery lookup must not adopt it as a committed attachment.
    {
        let mut state = fake.state.lock().unwrap();
        state.prepare_behavior = PrepareBehavior::Normal;
        state.save_behavior = SaveBehavior::FailBeforeCommit;
    }
    let before = ok(&socket, "list", json!({}))["items"]
        .as_array()
        .unwrap()
        .len();
    let error = rpc_error(&socket, "attachment_put", upload("rejected.png"));
    assert_eq!(error["code"], 400, "{error}");
    assert_eq!(error["data"]["type"], "node_request_invalid", "{error}");
    assert_eq!(error["data"]["retryable"], false, "{error}");
    assert_eq!(
        ok(&socket, "list", json!({}))["items"]
            .as_array()
            .unwrap()
            .len(),
        before,
        "a rejected save must not enter the snapshot"
    );

    // A lost save response is recovered through get_view when the node stored
    // the attachment matching the upload.
    fake.state.lock().unwrap().save_behavior = SaveBehavior::LoseResponseAfterCommit;
    let recovered = ok(&socket, "attachment_put", upload("recovered.png"));
    assert_eq!(recovered["type"], "attachment");
    assert_eq!(recovered["title"], "recovered.png");
    assert_eq!(attribute(&recovered, "hash"), json!(sha256_hex(&png)));
    assert_eq!(attribute(&recovered, "width"), json!(8));
    assert_eq!(attribute(&recovered, "height"), json!(5));
    let fetched = ok(&socket, "attachment_get", json!({ "id": recovered["id"] }));
    assert_eq!(
        fetched["data"].as_str().unwrap(),
        base64::engine::general_purpose::STANDARD.encode(&png)
    );

    // A receipt without a view rebuilds the same Content from the descriptor.
    fake.state.lock().unwrap().save_behavior = SaveBehavior::ViewMissing;
    let rebuilt = ok(&socket, "attachment_put", upload("rebuilt.png"));
    assert_eq!(rebuilt["type"], "attachment");
    assert_eq!(rebuilt["title"], "rebuilt.png");
    assert_eq!(attribute(&rebuilt, "hash"), json!(sha256_hex(&png)));
    assert_eq!(attribute(&rebuilt, "name"), json!("rebuilt.png"));
    assert_eq!(attribute(&rebuilt, "width"), json!(8));
    assert_eq!(attribute(&rebuilt, "height"), json!(5));

    // A view for another Content is rejected and not installed.
    fake.state.lock().unwrap().save_behavior = SaveBehavior::ViewWrongId;
    let before = ok(&socket, "list", json!({}))["items"]
        .as_array()
        .unwrap()
        .len();
    let error = rpc_error(&socket, "attachment_put", upload("wrong-view.png"));
    assert_eq!(error["code"], 502, "{error}");
    assert_eq!(error["data"]["type"], "node_validation_failed", "{error}");
    assert_eq!(error["data"]["check"], "view_content_id", "{error}");
    assert_eq!(error["data"]["retryable"], false, "{error}");
    assert_eq!(
        ok(&socket, "list", json!({}))["items"]
            .as_array()
            .unwrap()
            .len(),
        before,
        "a mismatched view must not enter the snapshot"
    );

    drop(server);
    let _ = std::fs::remove_dir_all(root);
}
