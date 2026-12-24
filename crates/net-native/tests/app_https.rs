use harmion_client::{Client, Subscription, SubscriptionNotification as Notice};
use harmion_domain::*;
use harmion_net_native::{SharedStore, SystemHost, app, tls::TlsIdentity};
use harmion_node::{application, storage::Identity};
use harmion_protocol::*;
use harmion_store_sqlite::SqliteStore;
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::watch, time::timeout};

mod support;
use support::OwnerApi;

#[tokio::test]
async fn pinned_app_api_save_replay_permissions_and_revocation() {
    let identity = Identity {
        cluster: ClusterId([1; 32]),
        node: NodeId([2; 32]),
        epoch: LogEpoch([3; 32]),
    };
    let mut db = SqliteStore::open(":memory:", identity).unwrap();
    let (_, admin) = application::bootstrap_admin(&mut db, &mut SystemHost, i64::MAX).unwrap();
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let info = ConnectionInfo {
        version: 2,
        cluster_id: hex(&identity.cluster.0),
        node_id: hex(&identity.node.0),
        certificate: Some(hex(tls.certificate())),
        endpoint: Some(endpoint.clone()),
        socket: None,
    };
    let registration = PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: info.cluster_id.clone(),
        node_id: info.node_id.clone(),
        binding: PeerBinding::Https {
            certificate: info.certificate.clone().unwrap(),
            endpoint,
        },
    };
    let owner = OwnerApi::start(store.clone(), tls.clone(), registration.clone(), None).await;
    let (stop, receiver) = watch::channel(false);
    let server = tokio::spawn(app::serve_tls(
        listener,
        store.clone(),
        tls,
        registration,
        receiver,
    ));
    let client = Client::new(info.clone(), *admin.expose_bytes()).unwrap();
    let capabilities = client.call("capabilities", &[]).await.unwrap();
    assert!(capabilities.get("oauth").is_none());
    assert_eq!(capabilities["query"], true);
    let methods = capabilities["methods"].as_array().unwrap();
    assert!(methods.iter().any(|method| method == "search"));
    for management in [
        "sync-status",
        "metrics",
        "issue-app",
        "change-grants",
        "inspect",
        "apps",
        "export",
    ] {
        assert!(
            !methods.iter().any(|method| method == management),
            "{management}"
        );
    }
    let status = owner.management().sync_status(None).await.unwrap();
    assert_eq!(status.local_high, "0");
    assert!(status.peers.is_empty());
    assert!(matches!(
        owner.call("sync-status", &[0; 31]).await,
        Err(error) if error.is_status(400)
    ));
    assert!(matches!(
        owner.management().sync_status(Some(UpdateId([99; 32]))).await,
        Err(error) if error.is_status(404)
    ));
    let content = ContentId([4; 32]);
    let request = SaveRequest {
        request_id: RequestId([5; 32]),
        content_id: content,
        command: Command::Create {
            fields: [(Field::Body, Value::Body("initial".into()))].into(),
        },
    };
    let saved = client.save(&request).await.unwrap();
    timeout(Duration::from_secs(1), store.local_save_notified())
        .await
        .unwrap();
    assert_eq!(saved, client.save(&request).await.unwrap());
    let read = client.get(content).await.unwrap();
    assert_eq!(read["content"]["body"], "initial");
    assert!(read.get("basis").is_none());
    assert!(read["content"].get("root").is_none());
    let second = SaveRequest {
        content_id: ContentId([6; 32]),
        request_id: RequestId([7; 32]),
        ..request.clone()
    };
    client.save(&second).await.unwrap();
    timeout(Duration::from_secs(1), store.local_save_notified())
        .await
        .unwrap();
    let page = client
        .query(query::Condition::And(vec![]), 1)
        .await
        .unwrap();
    assert_eq!(page.items[0]["content"]["id"], hex(&content.0));
    let tail = client.query_next(page.next.unwrap(), 1).await.unwrap();
    assert_eq!(tail.items[0]["content"]["id"], hex(&second.content_id.0));
    assert!(tail.next.is_none());
    let typed_view = client.get_view(content).await.unwrap();
    assert_eq!(typed_view.content.id, content);
    assert_eq!(typed_view.content.body, "initial");
    assert!(!typed_view.edit_token.is_none());
    let display = client.get_view_read_only(content).await.unwrap();
    assert_eq!(display.content.body, "initial");
    assert!(display.edit_token.is_none());
    let typed_receipt = client.save_result(&request).await.unwrap();
    assert_eq!(
        typed_receipt.update_id,
        UpdateId(unhex(saved["update_id"].as_str().unwrap()).unwrap())
    );
    assert_eq!(typed_receipt.view.as_ref().unwrap().content.body, "initial");
    let typed_page = client
        .query_views(query::Condition::And(vec![]), 1)
        .await
        .unwrap();
    assert_eq!(typed_page.items.len(), 1);
    assert_eq!(typed_page.items[0].content.id, content);
    let typed_tail = client
        .query_views_next(typed_page.next.unwrap(), 1)
        .await
        .unwrap();
    assert_eq!(typed_tail.items[0].content.id, second.content_id);
    assert!(typed_tail.next.is_none());
    let inspect = owner.management().inspect(content).await.unwrap();
    assert_eq!(inspect.view.content.id, content);
    assert!(inspect.candidates.contains_key(&Field::Body));
    assert!(!inspect.deleted);
    let conflicts = client.conflicts(content).await.unwrap();
    assert_eq!(conflicts.view.content.id, content);
    let changed = SaveRequest {
        command: Command::Create {
            fields: [(Field::Body, Value::Body("changed".into()))].into(),
        },
        ..request
    };
    let error = client.save(&changed).await.unwrap_err();
    assert_eq!(error.status(), Some(409));
    assert_eq!(
        error.api_code(),
        Some(&harmion_client::ApiErrorCode::RequestIdReuse)
    );
    let wrong = Client::new(info.clone(), [99; 32]).unwrap();
    let error = wrong.get(content).await.unwrap_err();
    assert_eq!(error.status(), Some(401));
    assert_eq!(
        error.api_code(),
        Some(&harmion_client::ApiErrorCode::Unauthenticated)
    );
    let mut wrong_pin = info.clone();
    wrong_pin.certificate = Some(hex(TlsIdentity::generate().unwrap().certificate()));
    assert!(matches!(
        Client::new(wrong_pin, *admin.expose_bytes())
            .unwrap()
            .get(content)
            .await,
        Err(harmion_client::Error::Transport)
    ));
    let issued = owner
        .call(
            "issue-app",
            &serde_json::to_vec(&IssueAppRequest {
                grants: GrantSpec {
                    read: Some(FilterSpec::All),
                    write: None,
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                expires_at: i64::MAX.to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let reader = Client::new(
        info.clone(),
        unhex(issued["credential"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    for operation in [
        "metrics",
        "sync-status",
        "sync",
        "inspect",
        "issue-app",
        "change-grants",
        "apps",
    ] {
        let error = reader.call(operation, &[7; 32]).await.unwrap_err();
        assert_eq!(error.status(), Some(400), "{operation}");
        assert_eq!(
            error.api_code(),
            Some(&harmion_client::ApiErrorCode::InvalidRequest),
            "{operation}"
        );
    }
    let saved_update = UpdateId(unhex(saved["update_id"].as_str().unwrap()).unwrap());
    let status = owner
        .management()
        .sync_status(Some(saved_update))
        .await
        .unwrap();
    assert_eq!(status.local_high, "2");
    assert_eq!(status.update, Some(hex(&saved_update.0)));
    let metrics = owner.call("metrics", &[]).await.unwrap();
    assert_eq!(metrics["contents"], "2");
    assert_eq!(metrics["visible_contents"], "2");
    assert_eq!(metrics["accepted_updates"], "2");
    assert_eq!(
        reader.get(content).await.unwrap()["content"]["body"],
        "initial"
    );
    assert!(matches!(
        reader.save(&changed).await,
        Err(error) if error.is_status(403)
    ));
    assert!(
        timeout(Duration::from_millis(50), store.local_save_notified())
            .await
            .is_err(),
        "replayed or rejected save triggered synchronization"
    );
    assert_eq!(capabilities["subscriptions"], true);
    let mut sub = reader
        .subscribe(query::Condition::And(vec![]))
        .await
        .unwrap();
    assert!(sub.contents().is_none());
    assert_eq!(
        reader.subscription_next(&mut sub).await.unwrap(),
        Notice::SnapshotChunk
    );
    assert!(sub.contents().is_none());
    assert_eq!(
        reader.subscription_next(&mut sub).await.unwrap(),
        Notice::SnapshotEnd
    );
    let frozen_edit = sub.contents().unwrap()[&content]["edit_token"].clone();
    let checkpoint = sub.checkpoint().unwrap();
    let mut sub = Subscription::from_checkpoint(checkpoint).unwrap();
    let update = SaveRequest {
        request_id: RequestId([8; 32]),
        content_id: content,
        command: Command::Edit {
            token: EditToken::from(unhex(read["edit_token"].as_str().unwrap()).unwrap()),
            fields: [(Field::Body, Value::Body("during long poll".into()))].into(),
        },
    };
    let (change, _) = tokio::join!(
        timeout(Duration::from_secs(3), reader.subscription_next(&mut sub)),
        async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            client.save(&update).await.unwrap();
        },
    );
    assert_eq!(
        change.unwrap().unwrap(),
        Notice::Changes {
            upserted: vec![content],
            removed: vec![]
        }
    );
    let latest = &sub.contents().unwrap()[&content];
    assert_eq!(latest["content"]["body"], "during long poll");
    assert_ne!(latest["edit_token"], frozen_edit);
    owner
        .call(
            "change-grants",
            &serde_json::to_vec(&ChangeGrantsRequest {
                app_id: issued["app_id"].as_str().unwrap().into(),
                grants: GrantSpec {
                    read: Some(FilterSpec::All),
                    write: None,
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                revoked: true,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        reader.get(content).await,
        Err(error) if error.is_status(401)
    ));
    assert!(matches!(
        reader.subscription_next(&mut sub).await,
        Err(error) if error.is_status(401)
    ));
    assert!(sub.contents().is_none());
    let mut owner_sub = client
        .subscribe(query::Condition::Or(vec![]))
        .await
        .unwrap();
    client.unsubscribe(&mut owner_sub).await.unwrap();
    assert_eq!(
        client.subscription_next(&mut owner_sub).await.unwrap(),
        Notice::ResetRequired
    );
    let oversized = ContentId([10; 32]);
    let create = SaveRequest {
        request_id: RequestId([11; 32]),
        content_id: oversized,
        command: Command::Create {
            fields: [(Field::Body, Value::Body("\u{1}".repeat(800_000)))].into(),
        },
    };
    let created = client.save(&create).await.unwrap();
    // The current view fits, but including its full candidate set does not.
    assert_eq!(
        client.get(oversized).await.unwrap()["content"]["body"]
            .as_str()
            .unwrap()
            .len(),
        800_000
    );
    assert!(matches!(
        client.call("conflicts", &oversized.0).await,
        Err(error) if error.is_status(413)
    ));
    assert!(matches!(
        owner.management().inspect(oversized).await,
        Err(error) if error.is_status(413)
    ));
    let edit = SaveRequest {
        request_id: RequestId([12; 32]),
        content_id: oversized,
        command: Command::Edit {
            token: EditToken::from(unhex(created["view"]["edit_token"].as_str().unwrap()).unwrap()),
            fields: [(
                Field::Attribute {
                    namespace: "test".into(),
                    key: "large".into(),
                },
                Value::Attribute(AttributeValue::String("\u{2}".repeat(800_000))),
            )]
            .into(),
        },
    };
    let receipt = client.save(&edit).await.unwrap();
    assert_eq!(receipt["saved"], true);
    assert!(receipt["view"].is_null());
    assert_eq!(receipt["view_error"], "response_too_large");
    assert_eq!(client.save(&edit).await.unwrap(), receipt);
    for _ in 0..2 {
        for operation in ["get", "conflicts"] {
            assert!(matches!(
                client.call(operation, &oversized.0).await,
                Err(error) if error.is_status(413)
            ));
        }
        assert!(matches!(
            owner.management().inspect(oversized).await,
            Err(error) if error.is_status(413)
        ));
    }
    // Rejected large reads must neither change the durable receipt nor reveal
    // response size to a credential that has already been revoked.
    assert_eq!(client.save(&edit).await.unwrap(), receipt);
    assert!(matches!(
        reader.get(oversized).await,
        Err(error) if error.is_status(401)
    ));
    // The page edit and image creation share one receipt boundary. A rejected
    // descriptor must leave the previous body intact, and replay is harmless.
    let image = ContentId([190; 32]);
    let bytes = b"image bytes";
    let mut upload = image.0.to_vec();
    upload.extend(5_u16.to_be_bytes());
    upload.extend(9_u16.to_be_bytes());
    upload.extend(b"a.pngimage/png");
    upload.extend(bytes);
    let issued = owner
        .call(
            "issue-app",
            &serde_json::to_vec(&IssueAppRequest {
                grants: GrantSpec {
                    read: Some(FilterSpec::All),
                    write: Some(FilterSpec::All),
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                expires_at: i64::MAX.to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    verify_batch_body_limit(&info, admin.expose_bytes()).await;
    let writer = Client::new(info, unhex(issued["credential"].as_str().unwrap()).unwrap()).unwrap();
    let descriptor = writer.call("original-prepare", &upload).await.unwrap();
    let descriptor = unhex_bytes(descriptor["descriptor"].as_str().unwrap(), 8192).unwrap();
    assert!(client.open_original(image).await.is_err());
    let current = client.get(content).await.unwrap();
    let attach = SaveRequest {
        content_id: content,
        request_id: RequestId([191; 32]),
        command: Command::Edit {
            token: EditToken::from(unhex(current["edit_token"].as_str().unwrap()).unwrap()),
            fields: [(
                Field::Body,
                Value::Body(format!("![[id:{}]]", hex(&image.0))),
            )]
            .into(),
        },
    };
    let batch = |desc: &[u8]| {
        let mut data = 1_u16.to_be_bytes().to_vec();
        data.extend((desc.len() as u32).to_be_bytes());
        data.extend(desc);
        data.extend(encode_save_request(&attach).unwrap());
        data
    };
    assert!(
        client
            .call(
                "original-commit",
                &batch(
                    &encode_save_request(&SaveRequest {
                        request_id: RequestId([192; 32]),
                        ..second.clone()
                    })
                    .unwrap()
                )
            )
            .await
            .is_err()
    );
    assert_eq!(
        client.get(content).await.unwrap()["content"],
        current["content"]
    );
    // A descriptor can arrive before the corresponding immutable CAS object.
    // No page update or receipt may escape a failed commit.
    let mut missing = decode_save_request(&descriptor).unwrap();
    if let Command::Create { fields } = &mut missing.command {
        fields.insert(
            Field::Attribute {
                namespace: "attachment".into(),
                key: "hash".into(),
            },
            Value::Attribute(AttributeValue::String(hex(&[42; 32]))),
        );
    }
    let missing_batch = batch(&encode_save_request(&missing).unwrap());
    assert!(
        writer
            .call("original-commit", &missing_batch)
            .await
            .is_err()
    );
    assert_eq!(
        client.get(content).await.unwrap()["content"],
        current["content"]
    );
    let batch = batch(&descriptor);
    let receipt = writer.call("original-commit", &batch).await.unwrap();
    assert_eq!(
        writer.call("original-commit", &batch).await.unwrap(),
        receipt
    );
    assert!(matches!(
        writer.call("original-commit", &missing_batch).await,
        Err(error) if error.is_status(409)
    ));
    assert_eq!(writer.open_original(image).await.unwrap(), bytes);
    let mut create = decode_save_request(&descriptor).unwrap();
    create.content_id = ContentId([230; 32]);
    create.request_id = RequestId([231; 32]);
    if let Command::Create { fields } = &mut create.command {
        fields.retain(|field, _| matches!(field, Field::Kind(_)));
        fields.insert(
            Field::Body,
            Value::Body(format!("![[id:{}]]", hex(&image.0))),
        );
    }
    let mut new_batch = batch[..6 + descriptor.len()].to_vec();
    new_batch.extend(encode_save_request(&create).unwrap());
    let saved = writer.call("original-commit", &new_batch).await.unwrap();
    assert_eq!(
        writer.call("original-commit", &new_batch).await.unwrap(),
        saved
    );
    // Copying readable metadata to another Content must not grant a read of the
    // same bytes. Only the uploaded bytes can produce a binding for the new ID.
    let mut copied = decode_save_request(&descriptor).unwrap();
    copied.content_id = ContentId([193; 32]);
    copied.request_id = RequestId([194; 32]);
    writer.save(&copied).await.unwrap();
    assert!(matches!(
        writer.open_original(copied.content_id).await,
        Err(error) if error.is_status(404)
    ));
    let mut original = None;
    owner
        .management()
        .export(|record| {
            if record["type"] == "original_chunk" {
                assert_eq!(record["offset"], 0);
                assert_eq!(record["size"], bytes.len());
                original = Some(record["hex"].as_str().unwrap().to_owned());
            }
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(original, Some(hex(bytes)));
    assert!(wrong.open_original(image).await.is_err());
    // The writer retained an edit token but no longer has read permission.
    // A conflict visible only in the authoritative graph must roll back.
    owner
        .call(
            "change-grants",
            &serde_json::to_vec(&ChangeGrantsRequest {
                app_id: issued["app_id"].as_str().unwrap().into(),
                grants: GrantSpec {
                    read: None,
                    write: Some(FilterSpec::All),
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                revoked: false,
                expires_at: None,
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let stale = SaveRequest {
        content_id: content,
        request_id: RequestId([195; 32]),
        command: Command::Edit {
            token: EditToken::from(unhex(current["edit_token"].as_str().unwrap()).unwrap()),
            fields: [(Field::Body, Value::Body("stale image edit".into()))].into(),
        },
    };
    let mut stale_batch = 1u16.to_be_bytes().to_vec();
    stale_batch.extend((descriptor.len() as u32).to_be_bytes());
    stale_batch.extend(&descriptor);
    stale_batch.extend(encode_save_request(&stale).unwrap());
    assert!(matches!(
        writer.call("original-commit", &stale_batch).await,
        Err(error) if error.is_status(400)
    ));
    assert_eq!(
        client.get(content).await.unwrap()["content"],
        receipt["view"]["content"]
    );
    assert_eq!(capabilities["save_batch_v1"], true);
    exercise_save_batch(&writer, &client, &owner).await;
    stop.send(true).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn display_only_reads_omit_the_edit_token() {
    let identity = Identity {
        cluster: ClusterId([11; 32]),
        node: NodeId([12; 32]),
        epoch: LogEpoch([13; 32]),
    };
    let mut db = SqliteStore::open(":memory:", identity).unwrap();
    let (_, admin) = application::bootstrap_admin(&mut db, &mut SystemHost, i64::MAX).unwrap();
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let info = ConnectionInfo {
        version: 2,
        cluster_id: hex(&identity.cluster.0),
        node_id: hex(&identity.node.0),
        certificate: Some(hex(tls.certificate())),
        endpoint: Some(endpoint.clone()),
        socket: None,
    };
    let registration = PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: info.cluster_id.clone(),
        node_id: info.node_id.clone(),
        binding: PeerBinding::Https {
            certificate: info.certificate.clone().unwrap(),
            endpoint,
        },
    };
    let (stop, receiver) = watch::channel(false);
    let server = tokio::spawn(app::serve_tls(
        listener,
        store.clone(),
        tls,
        registration,
        receiver,
    ));
    let client = Client::new(info, *admin.expose_bytes()).unwrap();
    let content = ContentId([14; 32]);
    client
        .save(&SaveRequest {
            request_id: RequestId([15; 32]),
            content_id: content,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("display".into()))].into(),
            },
        })
        .await
        .unwrap();

    let full = client.get(content).await.unwrap();
    assert!(full.get("edit_token").is_some());
    let display = client.get_read_only(content).await.unwrap();
    assert!(display.get("edit_token").is_none());
    assert_eq!(display["content"], full["content"]);

    let condition = query::Condition::And(vec![]);
    let full_page = client.query(condition.clone(), 10).await.unwrap();
    assert!(
        full_page
            .items
            .iter()
            .all(|item| item.get("edit_token").is_some())
    );
    let display_page = client.query_read_only(condition, 10).await.unwrap();
    assert!(!display_page.items.is_empty());
    assert!(
        display_page
            .items
            .iter()
            .all(|item| item.get("edit_token").is_none())
    );

    stop.send(true).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn negotiated_token_format_flows_through_get_save_and_query() {
    let identity = Identity {
        cluster: ClusterId([21; 32]),
        node: NodeId([22; 32]),
        epoch: LogEpoch([23; 32]),
    };
    let mut db = SqliteStore::open(":memory:", identity).unwrap();
    let (_, admin) = application::bootstrap_admin(&mut db, &mut SystemHost, i64::MAX).unwrap();
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let info = ConnectionInfo {
        version: 2,
        cluster_id: hex(&identity.cluster.0),
        node_id: hex(&identity.node.0),
        certificate: Some(hex(tls.certificate())),
        endpoint: Some(endpoint.clone()),
        socket: None,
    };
    let registration = PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: info.cluster_id.clone(),
        node_id: info.node_id.clone(),
        binding: PeerBinding::Https {
            certificate: info.certificate.clone().unwrap(),
            endpoint,
        },
    };
    let (stop, receiver) = watch::channel(false);
    let server = tokio::spawn(app::serve_tls(
        listener,
        store.clone(),
        tls,
        registration,
        receiver,
    ));
    let credential = *admin.expose_bytes();
    let v1 = Client::new(info.clone(), credential).unwrap();
    let v2 = Client::new(info, credential)
        .unwrap()
        .with_token_format(harmion_protocol::TokenFormat::V2);

    let content = ContentId([24; 32]);
    let created = v2
        .save(&SaveRequest {
            request_id: RequestId([25; 32]),
            content_id: content,
            command: Command::Create {
                fields: [(Field::Body, Value::Body("v2".into()))].into(),
            },
        })
        .await
        .unwrap();
    assert!(created["edit_token"].as_str().unwrap().len() > 64);

    let view = v2.get(content).await.unwrap();
    let token =
        EditToken(unhex_bytes(view["edit_token"].as_str().unwrap(), MAX_EDIT_TOKEN_BYTES).unwrap());
    assert!(token.as_bytes().len() > 32);
    let legacy = v1.get(content).await.unwrap();
    assert_eq!(legacy["edit_token"].as_str().unwrap().len(), 64);

    let edited = v2
        .save(&SaveRequest {
            request_id: RequestId([26; 32]),
            content_id: content,
            command: Command::Edit {
                token,
                fields: [(Field::Body, Value::Body("edited".into()))].into(),
            },
        })
        .await
        .unwrap();
    assert!(edited["edit_token"].as_str().unwrap().len() > 64);

    let page = v2.query(query::Condition::And(vec![]), 10).await.unwrap();
    assert!(
        page.items
            .iter()
            .all(|item| item["edit_token"].as_str().unwrap().len() > 64)
    );
    let legacy_page = v1.query(query::Condition::And(vec![]), 10).await.unwrap();
    assert!(
        legacy_page
            .items
            .iter()
            .all(|item| item["edit_token"].as_str().unwrap().len() == 64)
    );

    let mut sub = v2.subscribe(query::Condition::And(vec![])).await.unwrap();
    loop {
        match v2.subscription_next(&mut sub).await.unwrap() {
            Notice::SnapshotChunk => {}
            Notice::SnapshotEnd => break,
            other => panic!("unexpected {other:?}"),
        }
    }
    let contents = sub.contents().unwrap();
    assert!(
        contents
            .values()
            .all(|view| view["edit_token"].as_str().unwrap().len() > 64)
    );

    stop.send(true).unwrap();
    server.await.unwrap().unwrap();
}

async fn exercise_save_batch(client: &Client, admin: &Client, owner: &OwnerApi) {
    use batch::{BatchOperation, SaveBatch, encode_save_batch};
    let source = ContentId([220; 32]);
    let copy = ContentId([221; 32]);
    let body = |s: &str| [(Field::Body, Value::Body(s.into()))].into();
    let create = SaveRequest {
        request_id: RequestId([219; 32]),
        content_id: source,
        command: Command::Create {
            fields: body("selected"),
        },
    };
    let saved = client.save(&create).await.unwrap();
    let basis = EditToken::from(unhex(saved["edit_token"].as_str().unwrap()).unwrap());
    client
        .save(&SaveRequest {
            request_id: RequestId([218; 32]),
            content_id: source,
            command: Command::Edit {
                token: basis.clone(),
                fields: body("changed"),
            },
        })
        .await
        .unwrap();
    let mut request = SaveBatch {
        request_id: RequestId([217; 32]),
        operations: vec![
            BatchOperation {
                content_id: copy,
                command: Command::Create {
                    fields: body("selected"),
                },
            },
            BatchOperation {
                content_id: source,
                command: Command::Edit {
                    token: basis.clone(),
                    fields: body("conflicting"),
                },
            },
        ],
    };
    assert!(client.supports_save_batch().await.unwrap());
    let oversized_record = SaveBatch {
        request_id: RequestId([224; 32]),
        operations: vec![BatchOperation {
            content_id: copy,
            command: Command::Create {
                fields: body(&"x".repeat(MAX_RECORD_BYTES - 128)),
            },
        }],
    };
    assert!(encode_save_batch(&oversized_record).unwrap().len() <= MAX_RECORD_BYTES);
    assert!(matches!(
        client.save_batch(&oversized_record).await,
        Err(error) if error.is_status(413)
    ));
    let high = owner
        .management()
        .sync_status(None)
        .await
        .unwrap()
        .local_high;
    assert!(matches!(
        client
            .call("save-batch", &encode_save_batch(&request).unwrap())
            .await,
        Err(error) if error.is_status(409)
    ));
    assert!(admin.get(copy).await.is_err());
    assert_eq!(
        owner
            .management()
            .sync_status(None)
            .await
            .unwrap()
            .local_high,
        high
    );
    request.operations[1].command = Command::Edit {
        token: basis,
        fields: [(
            Field::Attribute {
                namespace: "capture".into(),
                key: "archived".into(),
            },
            Value::Attribute(AttributeValue::Bool(true)),
        )]
        .into(),
    };
    let (a, b) = tokio::join!(client.save_batch(&request), client.save_batch(&request));
    let receipt = a.unwrap();
    assert_eq!(receipt, b.unwrap());
    assert_eq!(receipt["saved"], true);
    let results = receipt["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert_ne!(results[0]["update_id"], results[1]["update_id"]);
    assert_eq!(
        admin.get(copy).await.unwrap()["content"]["body"],
        "selected"
    );
    let source_view = admin.get(source).await.unwrap();
    assert_eq!(source_view["content"]["body"], "changed");
    assert!(
        source_view["content"]["attributes"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!({"namespace":"capture","key":"archived","value":true}))
    );
    assert_eq!(
        owner
            .management()
            .sync_status(None)
            .await
            .unwrap()
            .local_high
            .parse::<u64>()
            .unwrap(),
        high.parse::<u64>().unwrap() + 2
    );
    request.operations.swap(0, 1);
    assert!(matches!(
        client
            .call("save-batch", &encode_save_batch(&request).unwrap())
            .await,
        Err(error) if error.is_status(409)
    ));
    let delete = SaveBatch {
        request_id: RequestId([216; 32]),
        operations: vec![BatchOperation {
            content_id: copy,
            command: Command::Delete {
                token: EditToken::from(unhex(results[0]["edit_token"].as_str().unwrap()).unwrap()),
            },
        }],
    };
    client
        .call("save-batch", &encode_save_batch(&delete).unwrap())
        .await
        .unwrap();
    assert!(admin.get(copy).await.is_err());
}

// Send HTTP directly because the SDK enforces its own size limit before sending.
async fn verify_batch_body_limit(info: &ConnectionInfo, credential: &[u8; 32]) {
    use http_body_util::Full;
    use hyper::{Request, body::Bytes};
    use hyper_util::rt::TokioIo;
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(rustls::pki_types::CertificateDer::from(
            unhex_bytes(info.certificate.as_deref().unwrap(), 65536).unwrap(),
        ))
        .unwrap();
    let config =
        rustls::ClientConfig::builder_with_provider(harmion_net_native::crypto_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect(info.endpoint.as_deref().unwrap())
        .await
        .unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(TLS_NAME.try_into().unwrap(), tcp)
        .await
        .unwrap();
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    let task = tokio::spawn(connection);
    let request = Request::post("/app/v1/save-batch")
        .header("host", TLS_NAME)
        .header("authorization", format!("Bearer {}", hex(credential)))
        .body(Full::new(Bytes::from(vec![0; MAX_RECORD_BYTES + 1])))
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    assert_eq!(response.status(), hyper::StatusCode::PAYLOAD_TOO_LARGE);
    drop(sender);
    task.abort();
}

#[tokio::test]
async fn search_api_exposes_fields_pagination_and_validation_errors() {
    use harmion_protocol::search::{
        SearchCoverage, SearchCursor, SearchField, SearchSemanticState, SearchSource,
    };
    let identity = Identity {
        cluster: ClusterId([11; 32]),
        node: NodeId([12; 32]),
        epoch: LogEpoch([13; 32]),
    };
    let mut db = SqliteStore::open(":memory:", identity).unwrap();
    let (_, admin) = application::bootstrap_admin(&mut db, &mut SystemHost, i64::MAX).unwrap();
    let store = SharedStore::new(db);
    let tls = Arc::new(TlsIdentity::generate().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let info = ConnectionInfo {
        version: 2,
        cluster_id: hex(&identity.cluster.0),
        node_id: hex(&identity.node.0),
        certificate: Some(hex(tls.certificate())),
        endpoint: Some(endpoint.clone()),
        socket: None,
    };
    let registration = PeerRegistration {
        signing_key: None,
        cluster_root: None,
        version: 2,
        cluster_id: info.cluster_id.clone(),
        node_id: info.node_id.clone(),
        binding: PeerBinding::Https {
            certificate: info.certificate.clone().unwrap(),
            endpoint,
        },
    };
    let owner = OwnerApi::start(store.clone(), tls.clone(), registration.clone(), None).await;
    let (stop, receiver) = watch::channel(false);
    let server = tokio::spawn(app::serve_tls(
        listener,
        store.clone(),
        tls,
        registration,
        receiver,
    ));
    let client = Client::new(info.clone(), *admin.expose_bytes()).unwrap();
    let capabilities = client.call("capabilities", &[]).await.unwrap();
    assert_eq!(capabilities["search"], true);
    assert_eq!(capabilities["search_max_page_items"], 32);
    assert_eq!(capabilities["search_ttl_seconds"], 300);
    assert_eq!(capabilities["search_max_active"], 64);
    assert_eq!(capabilities["search_max_results"], 1_000_000);
    assert_eq!(capabilities["search_max_fields"], 16);
    assert_eq!(capabilities["search_max_terms"], 16);
    assert_eq!(capabilities["search_max_text_bytes"], 1024);
    assert!(
        capabilities["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|method| method == "search")
    );
    let save = |id: u8, body: &str, title: &str| SaveRequest {
        request_id: RequestId([id; 32]),
        content_id: ContentId([id; 32]),
        command: Command::Create {
            fields: [
                (Field::Body, Value::Body(body.into())),
                (
                    Field::Attribute {
                        namespace: "wiki".into(),
                        key: "title".into(),
                    },
                    Value::Attribute(AttributeValue::String(title.into())),
                ),
            ]
            .into(),
        },
    };
    client
        .save(&save(1, "alpha beta plain", "Plain"))
        .await
        .unwrap();
    client
        .save(&save(2, "alpha beta body", "Alpha Title"))
        .await
        .unwrap();
    client.save(&save(3, "Maße", "German")).await.unwrap();

    let title = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let fields = [title.clone(), SearchField::Body];
    let page = client
        .search("alpha", Some(&fields), query::Condition::And(vec![]), 1)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, ContentId([2; 32]));
    assert_eq!(page.items[0].fields.len(), 2);
    assert_eq!(page.items[0].fields[0].field, title);
    assert!(page.items[0].fields[0].matched);
    assert_eq!(
        page.items[0].fields[0].excerpt.as_deref(),
        Some("Alpha Title")
    );
    assert_eq!(page.source, SearchSource::Node);
    assert_eq!(page.coverage, SearchCoverage::All);
    assert_eq!(page.semantic, SearchSemanticState::Unavailable);
    let first_cursor = page.next.unwrap();
    let tail = client.search_next(first_cursor, 10).await.unwrap();
    assert_eq!(tail.items.len(), 1);
    assert_eq!(tail.items[0].id, ContentId([1; 32]));
    assert!(tail.next.is_none());
    // Retrying a final page returns the same page while the cursor is valid.
    assert_eq!(client.search_next(first_cursor, 10).await.unwrap(), tail);
    assert!(matches!(
        client.search_next(SearchCursor([9; 32]), 10).await,
        Err(error) if error.is_status(410)
    ));

    // Case folding through the HTTP path.
    let folded = client
        .search(
            "MASSE",
            Some(&[SearchField::Body]),
            query::Condition::And(vec![]),
            10,
        )
        .await
        .unwrap();
    assert_eq!(folded.items.len(), 1);
    assert_eq!(folded.items[0].id, ContentId([3; 32]));

    // Missing/wrong credential is 401; a write-only app is 403.
    let wrong = Client::new(info.clone(), [99; 32]).unwrap();
    assert!(matches!(
        wrong
            .search("alpha", None, query::Condition::And(vec![]), 10)
            .await,
        Err(error) if error.is_status(401)
    ));
    let reader_issued = owner
        .call(
            "issue-app",
            &serde_json::to_vec(&IssueAppRequest {
                grants: GrantSpec {
                    read: Some(FilterSpec::All),
                    write: None,
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                expires_at: i64::MAX.to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let reader = Client::new(
        info.clone(),
        unhex(reader_issued["credential"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    // The reader app can start its own search, but cannot use another app's cursor.
    let reader_page = reader
        .search("alpha", None, query::Condition::And(vec![]), 10)
        .await
        .unwrap();
    assert_eq!(reader_page.items.len(), 2);
    let foreign = reader.search_next(first_cursor, 10).await;
    assert!(
        matches!(foreign, Err(ref error) if error.is_status(410)),
        "foreign cursor result: {foreign:?}"
    );
    let writer_issued = owner
        .call(
            "issue-app",
            &serde_json::to_vec(&IssueAppRequest {
                grants: GrantSpec {
                    read: None,
                    write: Some(FilterSpec::All),
                    call: false,
                    provide: false,
                    provide_names: Vec::new(),
                },
                expires_at: i64::MAX.to_string(),
            })
            .unwrap(),
        )
        .await
        .unwrap();
    let writer = Client::new(
        info,
        unhex(writer_issued["credential"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        writer
            .search("alpha", None, query::Condition::And(vec![]), 10)
            .await,
        Err(error) if error.is_status(403)
    ));

    // Request validation and malformed codec input.
    assert!(matches!(
        client.call("search", &[0]).await,
        Err(error) if error.is_status(400)
    ));
    assert!(matches!(
        client
            .search("   ", None, query::Condition::And(vec![]), 10)
            .await,
        Err(error) if error.is_status(400)
    ));
    assert!(matches!(
        client
            .search("alpha", Some(&[]), query::Condition::And(vec![]), 10)
            .await,
        Err(error) if error.is_status(400)
    ));
    assert!(matches!(
        client
            .search("alpha", None, query::Condition::And(vec![]), 0)
            .await,
        Err(error) if error.is_status(400)
    ));
    assert!(matches!(
        client
            .search("alpha", None, query::Condition::And(vec![]), 33)
            .await,
        Err(error) if error.is_status(400)
    ));
    assert!(matches!(
        client
            .search(&"a".repeat(1025), None, query::Condition::And(vec![]), 10)
            .await,
        Err(error) if error.is_status(400)
    ));
    assert!(matches!(
        client
            .search(
                &(0..17)
                    .map(|index| format!("x{index}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                None,
                query::Condition::And(vec![]),
                10
            )
            .await,
        Err(error) if error.is_status(400)
    ));
    let mut unique_fields = Vec::new();
    for index in 0..=16 {
        unique_fields.push(SearchField::Attribute {
            namespace: "wiki".into(),
            key: format!("k{index}"),
        });
    }
    assert!(matches!(
        client
            .search(
                "alpha",
                Some(&unique_fields),
                query::Condition::And(vec![]),
                10
            )
            .await,
        Err(error) if error.is_status(400)
    ));
    for bad in [
        SearchField::Attribute {
            namespace: String::new(),
            key: "title".into(),
        },
        SearchField::Attribute {
            namespace: "wiki".into(),
            key: String::new(),
        },
    ] {
        assert!(matches!(
            client
                .search("alpha", Some(&[bad]), query::Condition::And(vec![]), 10)
                .await,
            Err(error) if error.is_status(400)
        ));
    }
    // Duplicate fields are removed before the 16-field limit is checked.
    let duplicates = vec![SearchField::Body; 17];
    client
        .search(
            "alpha",
            Some(&duplicates),
            query::Condition::And(vec![]),
            10,
        )
        .await
        .unwrap();

    let missing = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "missing".into(),
    };
    let page = client
        .search(
            "beta",
            Some(&[missing, SearchField::Body]),
            query::Condition::And(vec![]),
            10,
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(!page.items[0].fields[0].matched);
    assert!(page.items[0].fields[0].excerpt.is_none());

    // The work budget maps to 429 search_too_broad.
    let chunk = format!("{}x", "ab".repeat(49));
    let mut big_body = String::with_capacity(300_000 + chunk.len());
    while big_body.len() < 300_000 {
        big_body.push_str(&chunk);
    }
    let big = SaveRequest {
        request_id: RequestId([77; 32]),
        content_id: ContentId([77; 32]),
        command: Command::Create {
            fields: [(Field::Body, Value::Body(big_body))].into(),
        },
    };
    client.save(&big).await.unwrap();
    assert!(matches!(
        client
            .search(&"ab".repeat(100), None, query::Condition::And(vec![]), 10)
            .await,
        Err(error) if error.is_status(429)
    ));

    // Fixed-session capacity maps to 429 search_capacity.
    let mut capacity_seen = false;
    for _ in 0..70 {
        match client
            .search("alpha", None, query::Condition::And(vec![]), 1)
            .await
        {
            Ok(_) => {}
            Err(error) if error.is_status(429) => {
                capacity_seen = true;
                break;
            }
            Err(error) => panic!("unexpected search error: {error:?}"),
        }
    }
    assert!(capacity_seen);

    let _ = stop.send(true);
    let _ = server.await;
}
