use super::*;

#[test]
fn subscription_connects_frozen_snapshot_to_changes_and_rechecks_read() {
    use harmion_node::subscription::Subscriptions;
    use harmion_protocol::{query::Condition, subscription::Event};

    let mut t = Test::new();
    let admin = t.admin.clone();
    let grants = Grants {
        read: Some(wiki()),
        ..Grants::default()
    };
    let (app_id, reader) = t.issue(grants.clone());
    let initial_token = t.create().view.unwrap().edit_token;
    let mut subscriptions = Subscriptions::default();
    let Event::SnapshotBegin {
        subscription,
        cursor,
    } = subscriptions
        .start(
            &mut t.store,
            &mut t.host,
            &reader,
            Condition::And(vec![]),
            TokenFormat::V1,
        )
        .unwrap()
    else {
        panic!("expected snapshot_begin")
    };
    assert_eq!(
        subscriptions
            .resume(&mut t.store, &mut t.host, &admin, subscription, cursor)
            .unwrap(),
        Some(Event::ResetRequired)
    );
    t.host.now += 1;
    let intermediate_token = t
        .save(
            &admin,
            2,
            Command::Edit {
                token: initial_token,
                fields: body("intermediate during snapshot"),
            },
        )
        .unwrap()
        .view
        .unwrap()
        .edit_token;
    t.host.now += 1;
    let latest_token = t
        .save(
            &admin,
            4,
            Command::Edit {
                token: intermediate_token,
                fields: body("updated during snapshot"),
            },
        )
        .unwrap()
        .view
        .unwrap()
        .edit_token;
    let Event::SnapshotChunk { items, cursor } = subscriptions
        .resume(&mut t.store, &mut t.host, &reader, subscription, cursor)
        .unwrap()
        .unwrap()
    else {
        panic!("expected snapshot_chunk")
    };
    assert_eq!(items[0].content.body, "base");
    let Event::SnapshotEnd { cursor: baseline } = subscriptions
        .resume(&mut t.store, &mut t.host, &reader, subscription, cursor)
        .unwrap()
        .unwrap()
    else {
        panic!("expected snapshot_end")
    };
    let Event::Changes {
        sequence,
        upserts,
        removes,
        ..
    } = subscriptions
        .resume(&mut t.store, &mut t.host, &reader, subscription, baseline)
        .unwrap()
        .unwrap()
    else {
        panic!("expected changes after snapshot_end")
    };
    assert_eq!(upserts[0].content.body, "updated during snapshot");
    assert_eq!(upserts.len(), 1);
    assert!(removes.is_empty());
    let Event::Changes {
        sequence: retried_sequence,
        cursor: applied,
        upserts,
        ..
    } = subscriptions
        .resume(&mut t.store, &mut t.host, &reader, subscription, baseline)
        .unwrap()
        .unwrap()
    else {
        panic!("expected retry from the last applied cursor")
    };
    assert!(retried_sequence > sequence);
    assert_eq!(upserts[0].content.body, "updated during snapshot");
    assert!(
        subscriptions
            .resume(&mut t.store, &mut t.host, &reader, subscription, applied)
            .unwrap()
            .is_none()
    );

    t.save(
        &admin,
        3,
        Command::Edit {
            token: latest_token,
            fields: [
                (Field::Body, Value::Body("now private".into())),
                (Field::Kind("wiki".into()), Value::Kind(false)),
            ]
            .into(),
        },
    )
    .unwrap();
    let Event::Changes {
        cursor,
        upserts,
        removes,
        ..
    } = subscriptions
        .resume(&mut t.store, &mut t.host, &reader, subscription, applied)
        .unwrap()
        .unwrap()
    else {
        panic!("expected removal")
    };
    assert!(upserts.is_empty());
    assert_eq!(removes, [content()]);

    // Shrinking and restoring a grant before resume still invalidates the generation.
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        app_id,
        Grants::default(),
        false,
        None,
    )
    .unwrap();
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        app_id,
        grants,
        false,
        None,
    )
    .unwrap();
    assert_eq!(
        subscriptions
            .resume(&mut t.store, &mut t.host, &reader, subscription, cursor)
            .unwrap(),
        Some(Event::ResetRequired)
    );
}

#[test]
fn subscription_requests_reset_when_retained_window_no_longer_covers_cursor() {
    use harmion_node::{storage::MAX_RETAINED_CHANGES, subscription::Subscriptions};
    use harmion_protocol::{query::Condition, subscription::Event};

    let mut t = Test::new();
    let admin = t.admin.clone();
    t.create();
    let mut subscriptions = Subscriptions::default();
    let Event::SnapshotBegin {
        subscription,
        cursor,
    } = subscriptions
        .start(
            &mut t.store,
            &mut t.host,
            &admin,
            Condition::And(vec![]),
            TokenFormat::V1,
        )
        .unwrap()
    else {
        panic!("expected snapshot_begin")
    };
    let snapshot = t.snapshot();
    t.store
        .transaction(|tx| {
            for _ in 0..=MAX_RETAINED_CHANGES {
                tx.put_search_projection(&snapshot)?;
            }
            let window = tx.change_window()?;
            assert_eq!(window.discarded_through, 2);
            assert_eq!(
                tx.changes_after(0, u32::MAX)?.len() as u64,
                MAX_RETAINED_CHANGES
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(
        subscriptions
            .resume(&mut t.store, &mut t.host, &admin, subscription, cursor)
            .unwrap(),
        Some(Event::ResetRequired)
    );
}

#[test]
fn public_query_uses_persisted_read_kinds_for_large_grants() {
    let mut t = Test::new();
    t.create();
    let mut kinds: BTreeSet<_> = (0..33_000).map(|id| format!("kind-{id}")).collect();
    kinds.insert("wiki".into());
    let (_, credential) = t.issue(Grants {
        read: Some(Filter::Kinds(kinds)),
        ..Grants::default()
    });
    let page = harmion_node::query::start(
        &mut t.store,
        &mut t.host,
        &credential,
        &harmion_protocol::query::Condition::And(vec![]),
        1,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert_eq!(page.items[0].content.id, content());
}

#[test]
fn queries_filter_conflicted_contents_and_survive_the_projection_upgrade() {
    use harmion_node::query;
    use harmion_protocol::query::Condition;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let (_, reader) = t.issue(read_write());
    t.create();
    let conflicted = ContentId([2; 32]);
    let mut create = create_request(2);
    create.content_id = conflicted;
    let token = app::save(&mut t.store, &mut t.host, &admin, &create)
        .unwrap()
        .view
        .unwrap()
        .edit_token;
    let edit = |n: u8, text: &str| {
        let mut request = request(
            n,
            Command::Edit {
                token: token.clone(),
                fields: body(text),
            },
        );
        request.content_id = conflicted;
        request
    };
    // Two requests from the same basis leave sibling body candidates.
    app::save(&mut t.store, &mut t.host, &admin, &edit(10, "left")).unwrap();
    app::save(&mut t.store, &mut t.host, &admin, &edit(11, "right")).unwrap();

    let page = query::start(
        &mut t.store,
        &mut t.host,
        &reader,
        &Condition::Conflicted,
        32,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].content.id, conflicted);
    assert_eq!(page.items[0].conflicts.len(), 1);

    // Rows projected before the flag existed are refilled from the graph.
    let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    db.execute_batch(
        "DROP INDEX search_conflicted;
         ALTER TABLE search_contents DROP COLUMN conflicted;
         PRAGMA user_version=18;",
    )
    .unwrap();
    drop(db);
    t.restart();
    let page = query::start(
        &mut t.store,
        &mut t.host,
        &reader,
        &Condition::Conflicted,
        32,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].content.id, conflicted);
}

#[test]
fn query_pages_freeze_membership_value_and_edit_basis_with_current_read_checks() {
    use harmion_node::query;
    use harmion_protocol::query::Condition;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let (_, reader) = app::issue_app(
        &mut t.store,
        &mut t.host,
        Actor::Owner,
        Grants {
            read: Some(wiki()),
            write: Some(wiki()),
            ..Grants::default()
        },
        query::QUERY_TTL_MICROS * 2,
    )
    .unwrap();
    let create = |t: &mut Test, id: u8| {
        let mut req = create_request(id);
        req.content_id = ContentId([id; 32]);
        app::save(&mut t.store, &mut t.host, &admin, &req)
            .unwrap()
            .view
            .unwrap()
            .edit_token
    };
    create(&mut t, 1);
    let second_token = create(&mut t, 2);
    let third_token = create(&mut t, 3);
    let first = query::start(
        &mut t.store,
        &mut t.host,
        &reader,
        &Condition::Kind("wiki".into()),
        1,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert_eq!(first.items[0].content.id, ContentId([1; 32]));
    let cursor = first.next.unwrap();
    assert!(matches!(
        query::next(
            &mut t.store,
            &mut t.host,
            &admin,
            cursor,
            1,
            true,
            TokenFormat::V1
        ),
        Err(Error::QueryExpired)
    ));

    t.host.now = 200;
    for (id, command) in [
        (
            2,
            Command::Edit {
                token: second_token,
                fields: body("new body"),
            },
        ),
        (
            3,
            Command::Edit {
                token: third_token,
                fields: [(Field::Kind("wiki".into()), Value::Kind(false))].into(),
            },
        ),
    ] {
        let mut req = request(10 + id, command);
        req.content_id = ContentId([id; 32]);
        app::save(&mut t.store, &mut t.host, &admin, &req).unwrap();
    }
    create(&mut t, 4);
    t.restart();
    let second = query::next(
        &mut t.store,
        &mut t.host,
        &reader,
        cursor,
        1,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    let repeated = query::next(
        &mut t.store,
        &mut t.host,
        &reader,
        cursor,
        1,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert_eq!(second.next, repeated.next);
    let item = &second.items[0];
    assert_eq!(item.content.id, ContentId([2; 32]));
    assert_eq!(item.content.body, "base");
    let mut req = request(
        40,
        Command::Edit {
            token: item.edit_token.clone(),
            fields: body("edit from frozen basis"),
        },
    );
    req.content_id = item.content.id;
    let saved = app::save(&mut t.store, &mut t.host, &reader, &req).unwrap();
    assert!(saved.view.unwrap().conflicts.contains(&Field::Body));
    let last = query::next(
        &mut t.store,
        &mut t.host,
        &reader,
        second.next.unwrap(),
        1,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert!(last.items.is_empty() && last.next.is_none());
    t.host.now = 100 + query::QUERY_TTL_MICROS;
    assert!(matches!(
        query::next(
            &mut t.store,
            &mut t.host,
            &reader,
            cursor,
            1,
            true,
            TokenFormat::V1
        ),
        Err(Error::QueryExpired)
    ));
}

#[test]
fn export_pins_all_content_at_start_and_reauthorizes_each_read() {
    use harmion_node::export::Snapshot;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let (owner_id, owner) = t.issue(Grants::administrator());
    let (_, reader) = t.issue(read_write());
    let original = t.create();
    let mut deleted = create_request(2);
    deleted.content_id = ContentId([2; 32]);
    let deleted_view = app::save(&mut t.store, &mut t.host, &admin, &deleted)
        .unwrap()
        .view
        .unwrap();
    let mut delete = request(
        3,
        Command::Delete {
            token: deleted_view.edit_token,
        },
    );
    delete.content_id = deleted.content_id;
    app::save(&mut t.store, &mut t.host, &admin, &delete).unwrap();
    assert!(matches!(
        Snapshot::start(&mut t.store, &reader, t.host.now),
        Err(Error::Forbidden)
    ));
    let snapshot = Snapshot::start(&mut t.store, &owner, t.host.now).unwrap();
    t.save(
        &admin,
        4,
        Command::Edit {
            token: original.view.unwrap().edit_token,
            fields: body("after export began"),
        },
    )
    .unwrap();
    let mut late = create_request(5);
    late.content_id = ContentId([3; 32]);
    app::save(&mut t.store, &mut t.host, &admin, &late).unwrap();

    assert_eq!(
        snapshot
            .ids(&mut t.store, &owner, t.host.now, None)
            .unwrap(),
        [content(), deleted.content_id]
    );
    assert_eq!(
        snapshot
            .ids(&mut t.store, &owner, t.host.now, Some(content()))
            .unwrap(),
        [deleted.content_id]
    );
    assert_eq!(
        snapshot
            .content(&mut t.store, &owner, t.host.now, content())
            .unwrap()
            .snapshot(content())
            .unwrap()
            .content
            .body,
        "base"
    );
    assert_eq!(
        snapshot
            .content(&mut t.store, &owner, t.host.now, deleted.content_id)
            .unwrap()
            .snapshot(deleted.content_id)
            .unwrap()
            .life,
        Life::Deleted
    );
    assert!(matches!(
        snapshot.ids(&mut t.store, &admin, t.host.now, None),
        Err(Error::Forbidden)
    ));
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        owner_id,
        Grants::administrator(),
        true,
        None,
    )
    .unwrap();
    assert!(matches!(
        snapshot.content(&mut t.store, &owner, t.host.now, content()),
        Err(Error::Unauthenticated)
    ));
}

#[test]
fn migration_preserves_v1_records_and_cursor_generation() {
    let mut t = Test::new();
    t.create();
    let all = harmion_protocol::query::Condition::And(vec![]);
    assert_eq!(
        t.store
            .transaction(|tx| tx.search_content_ids(&all, &Filter::All, None, 8))
            .unwrap(),
        [content()]
    );
    let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    // Reproduce the previous schema with its original log and identity intact.
    db.execute_batch(
        "DROP TABLE sync_failures; DROP TABLE sync_observations;
        DROP TABLE oauth_refresh; DROP TABLE oauth_access; DROP TABLE oauth_families;
        DROP TABLE oauth_codes; DROP TABLE oauth_clients;
        DROP TABLE grant_generations; DROP TABLE content_changes;
        DROP TABLE query_cursors; DROP TABLE query_basis; DROP TABLE query_sessions;
        DROP TABLE search_basis; DROP TABLE content_records;
        DROP TABLE search_elements; DROP TABLE search_attributes; DROP TABLE search_kinds; DROP TABLE search_contents;
        DROP TABLE request_results; DROP TABLE token_basis; DROP TABLE edit_tokens;
        DROP TABLE app_kinds; DROP TABLE apps; DROP TABLE identity_pins; DROP TABLE https_state; DROP TABLE https_challenges; DROP TABLE https_rate; DROP TABLE peers; DROP TABLE membership_identity; DROP TABLE membership_recovery_roots; DROP TABLE membership_root; DROP TABLE membership_log; DROP TABLE membership_cursors; PRAGMA user_version=1;",
    )
    .unwrap();
    t.restart();
    assert_eq!(t.count(), 1);
    assert_eq!(
        t.store
            .transaction(|tx| tx.search_content_ids(&all, &Filter::All, None, 8))
            .unwrap(),
        [content()]
    );
    assert_eq!(t.store.identity(), identity());
    assert_eq!(t.snapshot().content.body, "base");
    let (_, admin) = app::bootstrap_admin(&mut t.store, &mut t.host, 10_000).unwrap();
    app::get(&mut t.store, &mut t.host, &admin, content()).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 25);
}

#[test]
fn granting_read_later_does_not_add_historical_content_to_a_write_only_receipt() {
    let mut t = Test::new();
    let _admin = t.admin.clone();
    let (writer_id, writer) = t.issue(Grants {
        write: Some(Filter::All),
        ..Grants::default()
    });
    let req = create_request(1);
    let receipt = app::save(&mut t.store, &mut t.host, &writer, &req).unwrap();
    assert!(receipt.view.is_none());
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        writer_id,
        read_write(),
        false,
        None,
    )
    .unwrap();
    t.restart();
    assert_eq!(
        app::save(&mut t.store, &mut t.host, &writer, &req).unwrap(),
        receipt
    );
    assert_eq!(t.get(&writer).content.body, "base");
}

#[test]
fn legacy_body_index_is_removed_and_standard_search_works() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let created = t.create();
    let token = created.view.unwrap().edit_token;
    let admin = t.admin.clone();
    {
        let sql = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        sql.execute_batch(
            "CREATE VIRTUAL TABLE search_bodies USING fts5(
                content UNINDEXED, title, body, tokenize='trigram');
             INSERT INTO search_bodies(content,title,body) VALUES ('aa','old','old');
             PRAGMA user_version=19;",
        )
        .unwrap();
    }
    t.restart();
    let legacy: i64 = rusqlite::Connection::open(t.path.join("node.db"))
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='search_bodies'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy, 0);

    let sessions = node_search::Sessions::default();
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "base",
        Some(&[SearchField::Body]),
        &Condition::And(Vec::new()),
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);

    t.save(
        &admin,
        2,
        Command::Edit {
            token,
            fields: body("edited"),
        },
    )
    .unwrap();
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "edited",
        Some(&[SearchField::Body]),
        &Condition::And(Vec::new()),
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    let version: i64 = rusqlite::Connection::open(t.path.join("node.db"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 25);
}

#[test]
fn retention_reclaims_old_tokens_and_receipts_and_keeps_grandfathered_rows() {
    use harmion_node::application::{TokenPurpose, TokenState};
    let mut t = Test::new();
    let admin = t.admin.clone();
    t.host.now = 1_000;
    let created = t.create();
    let token = created.view.unwrap().edit_token;
    t.host.now = 3_000;
    t.save(
        &admin,
        2,
        Command::Edit {
            token: token.clone(),
            fields: body("edited"),
        },
    )
    .unwrap();
    // A row created before the retention policy carries created_at = 0.
    t.store
        .transaction(|tx| {
            tx.insert_token(
                EditToken::from([7; 32]),
                &TokenState {
                    content_id: content(),
                    basis: BTreeSet::new(),
                    purpose: TokenPurpose::Edit,
                    created_at: 0,
                },
            )
        })
        .unwrap();

    let deleted = t.store.gc_tokens(2_000).unwrap();
    assert_eq!(deleted, 1);
    t.store
        .transaction(|tx| {
            assert!(tx.token(&token)?.is_none());
            assert!(tx.token(&EditToken::from([7; 32]))?.is_some());
            Ok(())
        })
        .unwrap();

    // A live receipt still answers the same request without the reclaimed basis.
    let replay = t
        .save(
            &admin,
            2,
            Command::Edit {
                token: token.clone(),
                fields: body("edited"),
            },
        )
        .unwrap();
    assert!(replay.view.is_some());
    // A new request with the reclaimed basis must ask the app to get again.
    assert!(matches!(
        t.save(
            &admin,
            3,
            Command::Edit {
                token: token.clone(),
                fields: body("new"),
            },
        ),
        Err(Error::TokenExpired)
    ));
}

#[test]
fn admin_can_list_app_credentials_without_exposing_secrets() {
    let mut t = Test::new();
    let (id, _credential) = t.issue(read_write());
    let apps = app::list_apps(&mut t.store, Actor::Owner, t.host.now).unwrap();
    // The bootstrap credential is itself an app; the issued one is also listed.
    assert_eq!(apps.len(), 2);
    let issued = apps
        .iter()
        .find(|app| app.id == id)
        .expect("issued app listed");
    assert!(!issued.revoked);
    assert_eq!(issued.grants.read, read_write().read);
    assert_eq!(issued.grants.write, read_write().write);
    // A content-only credential cannot enumerate app credentials.
    let (_, limited) = t.issue(Grants {
        read: Some(wiki()),
        ..Grants::default()
    });
    assert!(matches!(
        app::list_apps(&mut t.store, &limited, t.host.now),
        Err(Error::Forbidden)
    ));
}

#[test]
fn only_the_owner_channel_can_change_grants_or_revoke_apps() {
    let mut t = Test::new();
    let admin = t.admin.clone();
    let id = t
        .store
        .transaction(|tx| Ok(tx.app_by_verifier(admin.verifier())?.unwrap().id))
        .unwrap();
    // An app credential, even the bootstrap administrator, is not the owner
    // management channel and cannot manage apps.
    assert!(matches!(
        app::change_grants(
            &mut t.store,
            t.host.now,
            &admin,
            id,
            read_write(),
            false,
            None,
        ),
        Err(Error::Forbidden)
    ));
    // The owner channel may revoke any app, including the bootstrap app.
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        id,
        read_write(),
        true,
        None,
    )
    .unwrap();
    let revoked = t.store.transaction(|tx| tx.app_by_id(id)).unwrap().unwrap();
    assert!(revoked.revoked);
    // And may narrow or extend other apps without self-lockout restrictions.
    let (other, _) = t.issue(read_write());
    app::change_grants(
        &mut t.store,
        t.host.now,
        Actor::Owner,
        other,
        read_write(),
        false,
        Some(t.host.now + 1_000_000),
    )
    .unwrap();
    let current = t
        .store
        .transaction(|tx| tx.app_by_id(other))
        .unwrap()
        .unwrap();
    assert_eq!(current.expires_at, t.host.now + 1_000_000);
    assert!(!current.revoked);
}

#[test]
fn change_grants_can_extend_expiry_within_bounds() {
    let mut t = Test::new();
    let (id, _) = t.issue(read_write());
    let _admin = t.admin.clone();
    let now = t.host.now;
    app::change_grants(
        &mut t.store,
        now,
        Actor::Owner,
        id,
        read_write(),
        false,
        Some(now + 1_000_000),
    )
    .unwrap();
    let app = t
        .store
        .transaction(|tx| tx.app_by_id(id))
        .unwrap()
        .expect("app");
    assert_eq!(app.expires_at, now + 1_000_000);
    // Past deadlines and absurd extensions are rejected.
    assert!(
        app::change_grants(
            &mut t.store,
            now,
            Actor::Owner,
            id,
            read_write(),
            false,
            Some(now - 1),
        )
        .is_err()
    );
    assert!(
        app::change_grants(
            &mut t.store,
            now,
            Actor::Owner,
            id,
            read_write(),
            false,
            Some(now + 20 * 365 * 24 * 60 * 60 * 1_000_000),
        )
        .is_err()
    );
}

#[test]
fn active_query_budget_is_per_app() {
    use harmion_node::query;

    let mut t = Test::new();
    let (_, first) = t.issue(read_write());
    let (_, second) = t.issue(read_write());
    t.create();
    let mut other = create_request(2);
    other.content_id = ContentId([2; 32]);
    app::save(&mut t.store, &mut t.host, &t.admin, &other).unwrap();
    let condition = Condition::And(Vec::new());
    for _ in 0..query::MAX_ACTIVE_QUERIES {
        let page = query::start(
            &mut t.store,
            &mut t.host,
            &first,
            &condition,
            1,
            true,
            TokenFormat::V1,
        )
        .unwrap();
        assert!(page.next.is_some());
    }
    assert!(matches!(
        query::start(
            &mut t.store,
            &mut t.host,
            &first,
            &condition,
            1,
            true,
            TokenFormat::V1,
        ),
        Err(Error::QueryCapacity)
    ));
    // Another App still gets its own query frame.
    let page = query::start(
        &mut t.store,
        &mut t.host,
        &second,
        &condition,
        1,
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert!(page.next.is_some());
}

#[test]
fn active_subscription_budget_is_per_app() {
    use harmion_node::subscription::{self, Subscriptions};
    use harmion_protocol::subscription::Event;

    let mut t = Test::new();
    let (_, first) = t.issue(read_write());
    let (_, second) = t.issue(read_write());
    let mut subscriptions = Subscriptions::default();
    for _ in 0..subscription::MAX_SUBSCRIPTIONS {
        assert!(matches!(
            subscriptions
                .start(
                    &mut t.store,
                    &mut t.host,
                    &first,
                    Condition::And(Vec::new()),
                    TokenFormat::V1,
                )
                .unwrap(),
            Event::SnapshotBegin { .. }
        ));
    }
    assert!(matches!(
        subscriptions.start(
            &mut t.store,
            &mut t.host,
            &first,
            Condition::And(Vec::new()),
            TokenFormat::V1,
        ),
        Err(Error::SubscriptionCapacity)
    ));
    // Another App still gets its own subscription frame.
    subscriptions
        .start(
            &mut t.store,
            &mut t.host,
            &second,
            Condition::And(Vec::new()),
            TokenFormat::V1,
        )
        .unwrap();
}
