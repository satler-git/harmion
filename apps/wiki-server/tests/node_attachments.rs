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
fn node_settings_create_and_update_match_the_android_format_under_wiki_write_grant() {
    let root = temp_root("settings");
    let node_dir = root.join("node");
    let fake = FakeNode::start("node-settings");
    let wiki = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("wiki");
    write_node_credentials_with_scope(
        &node_dir,
        &fake.socket,
        &format!("read:all write:kind:{wiki}"),
    );
    let server = start_server(&root, &node_dir);
    let socket = server.socket.clone();
    let template_id = "aa".repeat(32);

    // Android creates the settings Content with `wiki` + `folio-settings`
    // kinds, `wiki.schema = 1`, and `user.daily-template`. The default node
    // grant allows only `wiki`, which must still permit the create because the
    // node Write filter matches any of a Content's kinds.
    let created = ok(
        &socket,
        "create_page",
        json!({
            "title": "Folio 設定",
            "body": "",
            "tags": [],
            "aliases": [],
            "kinds": ["wiki", "folio-settings"],
            "attributes": [
                {"namespace": "wiki", "key": "schema", "value": 1},
                {"namespace": "user", "key": "daily-template", "value": template_id},
            ],
        }),
    );
    assert_eq!(created["title"], "Folio 設定");
    let kinds = created["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Json::as_str)
        .collect::<Vec<_>>();
    assert!(kinds.contains(&"wiki"), "{created}");
    assert!(kinds.contains(&"folio-settings"), "{created}");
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
        setting(&created, "user", "daily-template"),
        Some(json!(template_id))
    );
    assert_eq!(setting(&created, "wiki", "schema"), Some(json!(1)));
    let id = created["id"].as_str().unwrap().to_owned();

    // Desktop saves the complete attribute list through update_meta. The
    // Android attributes stay and the new settings key is added.
    let mut desired = created["attributes"].as_array().unwrap().clone();
    desired.push(json!({
        "namespace": "user",
        "key": "new-page-template",
        "value": template_id,
    }));
    let updated = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": created["rev"],
            "attributes": desired,
        }),
    );
    assert_eq!(
        setting(&updated, "user", "daily-template"),
        Some(json!(template_id))
    );
    assert_eq!(
        setting(&updated, "user", "new-page-template"),
        Some(json!(template_id))
    );
    assert_eq!(setting(&updated, "wiki", "schema"), Some(json!(1)));
    assert_eq!(
        updated["rev"].as_u64(),
        created["rev"].as_u64().map(|rev| rev + 1)
    );

    // A second settings save uses the revision the first update returned.
    let mut desired = updated["attributes"].as_array().unwrap().clone();
    desired.push(json!({
        "namespace": "user",
        "key": "home-sort",
        "value": "linked",
    }));
    let updated = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": updated["rev"],
            "attributes": desired,
        }),
    );
    assert_eq!(
        setting(&updated, "user", "home-sort"),
        Some(json!("linked"))
    );
    assert_eq!(
        setting(&updated, "user", "daily-template"),
        Some(json!(template_id))
    );

    // Consecutive title renames use the revision each earlier write returned.
    let renamed = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": updated["rev"],
            "title": "設定 2",
        }),
    );
    assert_eq!(renamed["title"], "設定 2");
    let renamed = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": renamed["rev"],
            "title": "設定 3",
        }),
    );
    assert_eq!(renamed["title"], "設定 3");
    assert_eq!(
        setting(&renamed, "user", "daily-template"),
        Some(json!(template_id)),
        "a title rename keeps the settings attributes"
    );

    // A body save_batch followed by a title update uses the revision the
    // receipt returned, the same sequence the Desktop save worker runs.
    let body = "# 設定 3\n\nbody";
    let receipt = ok(
        &socket,
        "save_batch",
        json!({
            "request_id": "99".repeat(32),
            "operations": [{
                "id": id,
                "edit_token": renamed["edit_token"],
                "body": body,
            }],
        }),
    );
    let operation = &receipt["operations"][0];
    assert_eq!(operation["status"], "saved");
    let titled = ok(
        &socket,
        "update_meta",
        json!({
            "id": id,
            "rev": operation["rev"],
            "title": "設定 4",
        }),
    );
    assert_eq!(titled["title"], "設定 4");
    assert_eq!(titled["body"], body);
    assert_eq!(
        setting(&titled, "user", "daily-template"),
        Some(json!(template_id))
    );

    let listed = ok(&socket, "list", json!({}));
    let item = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id.as_str())
        .expect("the settings Content is listed");
    assert_eq!(item["title"], "設定 4");
    assert!(
        item["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind == "folio-settings")
    );
    assert_eq!(setting(item, "user", "home-sort"), Some(json!("linked")));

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
