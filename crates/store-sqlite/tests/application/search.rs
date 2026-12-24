use super::*;

#[test]
fn search_ranks_fields_terms_typos_aliases_and_excerpts() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let sessions = node_search::Sessions::default();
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
        node_search::SEARCH_TTL_MICROS * 2,
    )
    .unwrap();
    let title = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let aliases = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "aliases".into(),
    };
    let create =
        |t: &mut Test, id: u8, body: &str, title: &str, kind: &str, aliases: Option<&[&str]>| {
            let mut fields: BTreeMap<Field, Value> = BTreeMap::new();
            fields.insert(Field::Body, Value::Body(body.into()));
            fields.insert(
                Field::Attribute {
                    namespace: "wiki".into(),
                    key: "title".into(),
                },
                Value::Attribute(AttributeValue::String(title.into())),
            );
            fields.insert(Field::Kind(kind.into()), Value::Kind(true));
            if let Some(aliases) = aliases {
                fields.insert(
                    Field::Attribute {
                        namespace: "wiki".into(),
                        key: "aliases".into(),
                    },
                    Value::Attribute(AttributeValue::Array(
                        aliases
                            .iter()
                            .map(|value| AttributeValue::String((*value).into()))
                            .collect(),
                    )),
                );
            }
            let request = SaveRequest {
                request_id: RequestId([id; 32]),
                content_id: ContentId([id; 32]),
                command: Command::Create { fields },
            };
            app::save(&mut t.store, &mut t.host, &admin, &request)
                .unwrap()
                .view
                .unwrap()
                .edit_token
        };
    create(&mut t, 1, "alpha beta plain", "Plain", "wiki", None);
    create(&mut t, 2, "alpha beta body", "Alpha Title", "wiki", None);
    create(&mut t, 3, "alpha alpha repeated", "Other", "wiki", None);
    create(&mut t, 4, "gamma 同期", "同期", "wiki", None);
    create(&mut t, 5, "同機", "Same reading", "wiki", None);
    create(&mut t, 6, "alpha hidden", "Hidden", "other", None);
    create(&mut t, 7, "wide ＡＢＣ", "Wide", "wiki", None);
    create(
        &mut t,
        8,
        "nothing here",
        "Aliased",
        "wiki",
        Some(&["first alias", "beta alias"]),
    );
    let all = Condition::And(Vec::new());
    let ids =
        |page: &node_search::SearchPage| page.items.iter().map(|item| item.id).collect::<Vec<_>>();

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "alpha",
        Some(&[title.clone(), SearchField::Body]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(
        ids(&page),
        vec![ContentId([2; 32]), ContentId([3; 32]), ContentId([1; 32])]
    );
    assert!(page.items[0].fields[0].matched);
    assert_eq!(
        page.items[0].fields[0].excerpt.as_deref(),
        Some("Alpha Title")
    );
    assert!(!page.items[2].fields[0].matched);
    assert_eq!(page.items[2].fields[0].excerpt.as_deref(), Some("Plain"));

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "alpha beta",
        None,
        &all,
        10,
    )
    .unwrap();
    assert_eq!(ids(&page), vec![ContentId([1; 32]), ContentId([2; 32])]);
    assert_eq!(page.items[0].fields.len(), 1);
    assert_eq!(page.items[0].fields[0].field, SearchField::Body);

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "alpa",
        Some(&[SearchField::Body]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(
        ids(&page),
        vec![ContentId([1; 32]), ContentId([2; 32]), ContentId([3; 32])]
    );
    assert!(page.items[0].fields[0].matched);
    assert!(
        page.items[0].fields[0]
            .excerpt
            .as_deref()
            .unwrap()
            .contains("alpha")
    );

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "同期",
        Some(&[SearchField::Body]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(ids(&page), vec![ContentId([4; 32])]);
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "同機",
        Some(&[SearchField::Body]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(ids(&page), vec![ContentId([5; 32])]);

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "abc",
        Some(&[SearchField::Body]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(ids(&page), vec![ContentId([7; 32])]);
    let excerpt = page.items[0].fields[0].excerpt.as_deref().unwrap();
    assert!(excerpt.contains("ＡＢＣ"));

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "alpha",
        Some(&[SearchField::Body]),
        &Condition::Kind("other".into()),
        10,
    )
    .unwrap();
    assert_eq!(ids(&page), vec![ContentId([6; 32])]);

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "alias",
        Some(&[aliases.clone(), SearchField::Body]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(ids(&page), vec![ContentId([8; 32])]);
    assert!(page.items[0].fields[0].matched);
    assert_eq!(
        page.items[0].fields[0].excerpt.as_deref(),
        Some("first alias")
    );
    assert!(!page.items[0].fields[1].matched);
}

#[test]
fn search_pages_fix_the_set_and_recheck_current_read_and_app() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let sessions = node_search::Sessions::default();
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
        node_search::SEARCH_TTL_MICROS * 2,
    )
    .unwrap();
    let create = |t: &mut Test, id: u8, body: &str, kind: &str| {
        let fields: BTreeMap<Field, Value> = [
            (Field::Body, Value::Body(body.into())),
            (Field::Kind(kind.into()), Value::Kind(true)),
        ]
        .into();
        let request = SaveRequest {
            request_id: RequestId([id; 32]),
            content_id: ContentId([id; 32]),
            command: Command::Create { fields },
        };
        app::save(&mut t.store, &mut t.host, &admin, &request)
            .unwrap()
            .view
            .unwrap()
            .edit_token
    };
    create(&mut t, 1, "page one", "wiki");
    let second = create(&mut t, 2, "page two", "wiki");
    create(&mut t, 3, "page three", "wiki");
    let all = Condition::And(Vec::new());
    let body = Some(&[SearchField::Body][..]);
    let first = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "page",
        body,
        &all,
        1,
    )
    .unwrap();
    assert_eq!(first.items[0].id, ContentId([1; 32]));
    let cursor = first.next.unwrap();
    assert!(matches!(
        node_search::next(&sessions, &mut t.store, &mut t.host, &admin, cursor, 1),
        Err(Error::SearchExpired)
    ));

    let request = SaveRequest {
        request_id: RequestId([20; 32]),
        content_id: ContentId([2; 32]),
        command: Command::Edit {
            token: second,
            fields: [(Field::Kind("wiki".into()), Value::Kind(false))].into(),
        },
    };
    app::save(&mut t.store, &mut t.host, &admin, &request).unwrap();
    create(&mut t, 4, "page four", "wiki");

    let second_page =
        node_search::next(&sessions, &mut t.store, &mut t.host, &reader, cursor, 1).unwrap();
    assert!(second_page.items.is_empty());
    let next = second_page.next.unwrap();
    let repeated =
        node_search::next(&sessions, &mut t.store, &mut t.host, &reader, cursor, 1).unwrap();
    assert!(repeated.items.is_empty());
    assert_eq!(repeated.next, Some(next));
    let third = node_search::next(&sessions, &mut t.store, &mut t.host, &reader, next, 1).unwrap();
    assert_eq!(third.items[0].id, ContentId([3; 32]));
    assert!(third.next.is_none());
    assert!(third.items.iter().all(|item| item.id != ContentId([4; 32])));
    let retried =
        node_search::next(&sessions, &mut t.store, &mut t.host, &reader, next, 1).unwrap();
    assert_eq!(retried, third);

    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "page",
        body,
        &all,
        1,
    )
    .unwrap();
    let cursor = page.next.unwrap();
    t.host.now = 100 + node_search::SEARCH_TTL_MICROS;
    assert!(matches!(
        node_search::next(&sessions, &mut t.store, &mut t.host, &reader, cursor, 1),
        Err(Error::SearchExpired)
    ));
}

#[test]
fn search_index_is_backfilled_on_open_and_updated_by_edits() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let sessions = node_search::Sessions::default();
    let admin = t.admin.clone();
    let created = t.create();
    let token = created.view.unwrap().edit_token;
    t.save(
        &admin,
        2,
        Command::Edit {
            token,
            fields: [
                (Field::Body, Value::Body("new searchable body".into())),
                (
                    Field::Attribute {
                        namespace: "wiki".into(),
                        key: "title".into(),
                    },
                    Value::Attribute(AttributeValue::String("Search Title".into())),
                ),
            ]
            .into(),
        },
    )
    .unwrap();
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch(
            "DROP TABLE search_field_grams;
             DROP TABLE search_fields;
             DROP TABLE search_index_meta;
             PRAGMA user_version=24;",
        )
        .unwrap();
    }
    t.restart();
    let all = Condition::And(Vec::new());
    let title = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "searchable",
        Some(&[SearchField::Body]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "search",
        Some(std::slice::from_ref(&title)),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch("DROP TABLE search_fields;").unwrap();
    }
    t.restart();
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "search",
        Some(&[title]),
        &all,
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
}

#[test]
fn search_sessions_are_bounded_and_expired_sessions_are_reclaimed() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let sessions = node_search::Sessions::default();
    let admin = t.admin.clone();
    let (_, reader) = app::issue_app(
        &mut t.store,
        &mut t.host,
        Actor::Owner,
        Grants {
            read: Some(Filter::All),
            ..Grants::default()
        },
        node_search::SEARCH_TTL_MICROS * 4,
    )
    .unwrap();
    let create = |t: &mut Test, id: u8, body: &str| {
        let request = SaveRequest {
            request_id: RequestId([id; 32]),
            content_id: ContentId([id; 32]),
            command: Command::Create {
                fields: [(Field::Body, Value::Body(body.into()))].into(),
            },
        };
        app::save(&mut t.store, &mut t.host, &admin, &request).unwrap();
    };
    create(&mut t, 1, "capacity one");
    create(&mut t, 2, "capacity two");
    let all = Condition::And(Vec::new());
    let body = Some(&[SearchField::Body][..]);
    let mut cursors = Vec::new();
    for _ in 0..node_search::MAX_ACTIVE_SEARCHES {
        let page = node_search::start(
            &sessions,
            &mut t.store,
            &mut t.host,
            &reader,
            "capacity",
            body,
            &all,
            1,
        )
        .unwrap();
        assert!(page.next.is_some());
        cursors.push(page.next.unwrap());
    }
    assert!(matches!(
        node_search::start(
            &sessions,
            &mut t.store,
            &mut t.host,
            &reader,
            "capacity",
            body,
            &all,
            1,
        ),
        Err(Error::SearchCapacity)
    ));
    t.host.now += node_search::SEARCH_TTL_MICROS;
    assert!(matches!(
        node_search::next(&sessions, &mut t.store, &mut t.host, &reader, cursors[0], 1),
        Err(Error::SearchExpired)
    ));
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &reader,
        "capacity",
        body,
        &all,
        1,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
}

#[test]
fn active_search_budget_is_per_app() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let sessions = node_search::Sessions::default();
    let admin = t.admin.clone();
    let grants = Grants {
        read: Some(Filter::All),
        ..Grants::default()
    };
    let issue = |t: &mut Test| {
        app::issue_app(
            &mut t.store,
            &mut t.host,
            Actor::Owner,
            grants.clone(),
            node_search::SEARCH_TTL_MICROS * 4,
        )
        .unwrap()
        .1
    };
    let first = issue(&mut t);
    let second = issue(&mut t);
    let create = |t: &mut Test, id: u8, body: &str| {
        let request = SaveRequest {
            request_id: RequestId([id; 32]),
            content_id: ContentId([id; 32]),
            command: Command::Create {
                fields: [(Field::Body, Value::Body(body.into()))].into(),
            },
        };
        app::save(&mut t.store, &mut t.host, &admin, &request).unwrap();
    };
    create(&mut t, 1, "capacity one");
    create(&mut t, 2, "capacity two");
    let all = Condition::And(Vec::new());
    let body = Some(&[SearchField::Body][..]);
    for _ in 0..node_search::MAX_ACTIVE_SEARCHES {
        node_search::start(
            &sessions,
            &mut t.store,
            &mut t.host,
            &first,
            "capacity",
            body,
            &all,
            1,
        )
        .unwrap();
    }
    assert!(matches!(
        node_search::start(
            &sessions,
            &mut t.store,
            &mut t.host,
            &first,
            "capacity",
            body,
            &all,
            1,
        ),
        Err(Error::SearchCapacity)
    ));
    // Another App still gets its own fixed-result frame.
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &second,
        "capacity",
        body,
        &all,
        1,
    )
    .unwrap();
    assert!(page.next.is_some());
}

#[test]
fn search_index_candidates_cover_typos_casefold_and_fields() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let sessions = node_search::Sessions::default();
    let bodies: Vec<(u8, &str)> = vec![
        (1, "Maße"),
        (2, "Straße"),
        (3, "ΟΣ"),
        (4, "abcdefgh"),
        (5, "abcdefg"),
        (6, "abcde"),
        (7, "alpha"),
        (8, "東京都"),
        (9, "searchable content"),
        (10, "gamma delta"),
        (11, "abcde alpha"),
    ];
    let mut contents = Vec::new();
    for (id, body) in &bodies {
        let request = SaveRequest {
            request_id: RequestId([*id; 32]),
            content_id: ContentId([*id; 32]),
            command: Command::Create {
                fields: [(Field::Body, Value::Body((*body).into()))].into(),
            },
        };
        app::save(&mut t.store, &mut t.host, &admin, &request).unwrap();
        contents.push((
            ContentId([*id; 32]),
            Content {
                id: ContentId([*id; 32]),
                body: (*body).into(),
                attributes: BTreeMap::new(),
                kinds: BTreeSet::new(),
            },
        ));
    }
    let fields = [SearchField::Body];
    let all = Condition::And(Vec::new());
    for text in [
        "MASSE",
        "STRASSE",
        "οσ",
        "abxdefgh",
        "abxdeyg",
        "abced",
        "abxde",
        "abde",
        "abxcde",
        "alpha abcde",
        "東京",
    ] {
        let query = node_search::parse_query(text, Some(&fields), &all).unwrap();
        let mut scored = Vec::new();
        for (id, content) in &contents {
            let projections = node_search::projection_values(content);
            let mut values = vec![Vec::new(); fields.len()];
            for projection in projections {
                if let Some(index) = fields.iter().position(|field| field == &projection.field) {
                    values[index].push(projection.normalized);
                }
            }
            if let Some(score) = node_search::score_content(&query.terms, &fields, &values) {
                scored.push((score, 0i64, *id));
            }
        }
        scored.sort_by(|a, b| node_search::rank_order(&a.0, a.1, a.2, &b.0, b.1, b.2));
        let expected: Vec<ContentId> = scored.into_iter().map(|(_, _, id)| id).collect();
        let page = node_search::start(
            &sessions,
            &mut t.store,
            &mut t.host,
            &admin,
            text,
            Some(&fields),
            &all,
            32,
        )
        .unwrap();
        let actual: Vec<ContentId> = page.items.iter().map(|item| item.id).collect();
        assert_eq!(actual, expected, "query {text}");
    }
}

#[test]
fn search_index_detects_corruption_and_rebuilds() {
    use harmion_node::search as node_search;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let created = t.create();
    let token = created.view.unwrap().edit_token;
    t.save(
        &admin,
        2,
        Command::Edit {
            token,
            fields: [(Field::Body, Value::Body("stable needle".into()))].into(),
        },
    )
    .unwrap();
    let search = |t: &mut Test, sessions: &node_search::Sessions| {
        node_search::start(
            sessions,
            &mut t.store,
            &mut t.host,
            &admin,
            "needle",
            None,
            &Condition::And(Vec::new()),
            10,
        )
        .unwrap();
    };
    let sessions = node_search::Sessions::default();
    search(&mut t, &sessions);
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch("UPDATE search_index_meta SET version='garbage';")
            .unwrap();
    }
    t.restart();
    search(&mut t, &sessions);
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch("DELETE FROM search_fields WHERE id=(SELECT MIN(id) FROM search_fields);")
            .unwrap();
    }
    t.restart();
    search(&mut t, &sessions);
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch(
            "DELETE FROM search_field_grams WHERE rowid=(SELECT MIN(id) FROM search_fields);",
        )
        .unwrap();
    }
    t.restart();
    search(&mut t, &sessions);
    // Runtime loss of the FTS table maps to a dedicated unavailable error.
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch("DROP TABLE search_field_grams;").unwrap();
    }
    let sessions = node_search::Sessions::default();
    let runtime = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "needle",
        None,
        &Condition::And(Vec::new()),
        10,
    );
    assert!(matches!(runtime, Err(Error::SearchUnavailable)));
    t.restart();
    search(&mut t, &sessions);

    // A wrong FTS tokenizer/options is detected even when row counts match.
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch(
            "ALTER TABLE search_field_grams RENAME TO old_grams;
             CREATE VIRTUAL TABLE search_field_grams USING fts5(
                 grams, tokenize='porter', detail=none, columnsize=0);
             INSERT INTO search_field_grams(rowid,grams)
                 SELECT rowid,grams FROM old_grams;
             DROP TABLE old_grams;",
        )
        .unwrap();
    }
    t.restart();
    search(&mut t, &sessions);

    // A wrong-shaped field table is also rebuilt rather than trusted.
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch(
            "ALTER TABLE search_fields RENAME TO old_fields;
             CREATE TABLE search_fields(x INTEGER);
             DROP TABLE old_fields;",
        )
        .unwrap();
    }
    t.restart();
    search(&mut t, &sessions);
}

#[test]
fn version_6_database_gains_the_search_index_before_projection() {
    use harmion_node::search as node_search;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let created = t.create();
    let token = created.view.unwrap().edit_token;
    t.save(
        &admin,
        2,
        Command::Edit {
            token,
            fields: [(Field::Body, Value::Body("version six needle".into()))].into(),
        },
    )
    .unwrap();
    {
        let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
        db.execute_batch(
            "DROP TABLE content_records;
             DROP TABLE search_basis;
             DROP TABLE query_cursors;
             DROP TABLE query_basis;
             DROP TABLE query_sessions;
             DROP TABLE search_field_grams;
             DROP TABLE search_fields;
             DROP TABLE search_index_meta;
             DROP TABLE sync_failures;
             DROP TABLE sync_observations;
             DROP TABLE identity_pins;
             DROP TABLE https_state;
             DROP TABLE https_challenges;
             DROP TABLE https_rate;
             DROP TABLE oauth_refresh;
             DROP TABLE oauth_access;
             DROP TABLE oauth_families;
             DROP TABLE oauth_codes;
            
             DROP TABLE oauth_clients;
             DROP TABLE grant_generations;
             DROP TABLE content_changes;
             PRAGMA user_version=6;",
        )
        .unwrap();
    }
    t.restart();
    let sessions = node_search::Sessions::default();
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "needle",
        None,
        &Condition::And(Vec::new()),
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
}

#[test]
fn search_rejects_excessive_candidate_work() {
    use harmion_node::search as node_search;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let chunk = format!("{}x", "ab".repeat(49));
    let mut body = String::with_capacity(300_000 + chunk.len());
    while body.len() < 300_000 {
        body.push_str(&chunk);
    }
    let request = SaveRequest {
        request_id: RequestId([77; 32]),
        content_id: ContentId([77; 32]),
        command: Command::Create {
            fields: [(Field::Body, Value::Body(body))].into(),
        },
    };
    app::save(&mut t.store, &mut t.host, &admin, &request).unwrap();
    let sessions = node_search::Sessions::default();
    let result = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        &"ab".repeat(100),
        None,
        &Condition::And(Vec::new()),
        10,
    );
    assert!(matches!(result, Err(Error::SearchTooBroad)));
}

#[test]
fn search_pages_respect_the_response_byte_budget() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let key = "k".repeat(270_000);
    let field = SearchField::Attribute {
        namespace: "wiki".into(),
        key: key.clone(),
    };
    for id in 1..=32u8 {
        let mut fields: BTreeMap<Field, Value> = BTreeMap::new();
        fields.insert(Field::Body, Value::Body("needle".into()));
        fields.insert(
            Field::Attribute {
                namespace: "wiki".into(),
                key: key.clone(),
            },
            Value::Attribute(AttributeValue::String("needle".into())),
        );
        let request = SaveRequest {
            request_id: RequestId([id; 32]),
            content_id: ContentId([id; 32]),
            command: Command::Create { fields },
        };
        app::save(&mut t.store, &mut t.host, &admin, &request).unwrap();
    }
    let sessions = node_search::Sessions::default();
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "needle",
        Some(&[field]),
        &Condition::And(Vec::new()),
        32,
    )
    .unwrap();
    assert!(!page.items.is_empty());
    assert!(page.items.len() < 32);
    assert!(page.next.is_some());
}

#[test]
fn search_fixed_item_reports_unmatched_after_content_changes() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let create = |t: &mut Test, id: u8, body_text: &str| {
        let request = SaveRequest {
            request_id: RequestId([id; 32]),
            content_id: ContentId([id; 32]),
            command: Command::Create {
                fields: [(Field::Body, Value::Body(body_text.into()))].into(),
            },
        };
        app::save(&mut t.store, &mut t.host, &admin, &request)
            .unwrap()
            .view
            .unwrap()
            .edit_token
    };
    create(&mut t, 1, "match first");
    let token = create(&mut t, 2, "match second");
    let sessions = node_search::Sessions::default();
    let fields = [SearchField::Body];
    let condition = Condition::And(Vec::new());
    let first = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        "match",
        Some(&fields),
        &condition,
        1,
    )
    .unwrap();
    assert_eq!(first.items[0].id, ContentId([1; 32]));
    let cursor = first.next.unwrap();
    app::save(
        &mut t.store,
        &mut t.host,
        &admin,
        &SaveRequest {
            request_id: RequestId([20; 32]),
            content_id: ContentId([2; 32]),
            command: Command::Edit {
                token,
                fields: [(Field::Body, Value::Body("changed completely".into()))].into(),
            },
        },
    )
    .unwrap();
    let second =
        node_search::next(&sessions, &mut t.store, &mut t.host, &admin, cursor, 1).unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].id, ContentId([2; 32]));
    assert!(!second.items[0].fields[0].matched);
    assert_eq!(
        second.items[0].fields[0].excerpt.as_deref(),
        Some("changed completely")
    );
}

#[test]
fn search_index_tracks_deletion_and_restoration() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let token = t.create().view.unwrap().edit_token;
    let sessions = node_search::Sessions::default();
    let fields = [SearchField::Body];
    let condition = Condition::And(Vec::new());
    let search = |t: &mut Test, sessions: &node_search::Sessions| {
        node_search::start(
            sessions,
            &mut t.store,
            &mut t.host,
            &admin,
            "base",
            Some(&fields),
            &condition,
            10,
        )
        .unwrap()
        .items
        .len()
    };
    assert_eq!(search(&mut t, &sessions), 1);
    t.save(&admin, 20, Command::Delete { token }).unwrap();
    assert_eq!(search(&mut t, &sessions), 0);
    let inspect = app::inspect(&mut t.store, &mut t.host, Actor::Owner, content()).unwrap();
    t.save(
        &admin,
        21,
        Command::Restore {
            token: inspect.view.edit_token,
            fields: [(Field::Body, Value::Body("base restored".into()))].into(),
        },
    )
    .unwrap();
    assert_eq!(search(&mut t, &sessions), 1);
}

#[test]
fn search_page_bounds_large_non_matching_field_work() {
    use harmion_node::search as node_search;
    use harmion_protocol::search::SearchField;

    let mut t = Test::new();
    let admin = t.admin.clone();
    let big = "z".repeat(500_000);
    let request = SaveRequest {
        request_id: RequestId([88; 32]),
        content_id: ContentId([88; 32]),
        command: Command::Create {
            fields: [
                (Field::Body, Value::Body("a".repeat(1024))),
                (
                    Field::Attribute {
                        namespace: "wiki".into(),
                        key: "big".into(),
                    },
                    Value::Attribute(AttributeValue::String(big)),
                ),
            ]
            .into(),
        },
    };
    app::save(&mut t.store, &mut t.host, &admin, &request).unwrap();
    let sessions = node_search::Sessions::default();
    let fields = [
        SearchField::Attribute {
            namespace: "wiki".into(),
            key: "big".into(),
        },
        SearchField::Body,
    ];
    let page = node_search::start(
        &sessions,
        &mut t.store,
        &mut t.host,
        &admin,
        &"a".repeat(1024),
        Some(&fields),
        &Condition::And(Vec::new()),
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(!page.items[0].fields[0].matched);
    assert!(page.items[0].fields[1].matched);
}
