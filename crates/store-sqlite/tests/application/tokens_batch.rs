use super::*;

fn edit_token_rows(path: &std::path::Path) -> i64 {
    let db = rusqlite::Connection::open(path.join("node.db")).unwrap();
    db.query_row("SELECT COUNT(*) FROM edit_tokens", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn display_reads_do_not_mint_edit_tokens() {
    let mut t = Test::new();
    t.create();
    let (_, reader) = t.issue(Grants {
        read: Some(wiki()),
        ..Grants::default()
    });
    let before = edit_token_rows(&t.path);

    let view = app::get_with_tokens(
        &mut t.store,
        &mut t.host,
        &reader,
        content(),
        false,
        TokenFormat::V1,
    )
    .unwrap();
    assert_eq!(view.edit_token, EditToken::none());
    let page = harmion_node::query::start(
        &mut t.store,
        &mut t.host,
        &reader,
        &Condition::Kind("wiki".into()),
        32,
        false,
        TokenFormat::V1,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].edit_token, EditToken::none());
    assert_eq!(edit_token_rows(&t.path), before);

    let view = app::get_with_tokens(
        &mut t.store,
        &mut t.host,
        &reader,
        content(),
        true,
        TokenFormat::V1,
    )
    .unwrap();
    assert_ne!(view.edit_token, EditToken::none());
    assert_eq!(edit_token_rows(&t.path), before + 1);
}

#[test]
fn self_describing_tokens_survive_reopen_without_rows() {
    let mut t = Test::new();
    t.create();
    let (_, reader) = t.issue(read_write());
    let before = edit_token_rows(&t.path);

    let view = app::get_with_tokens(
        &mut t.store,
        &mut t.host,
        &reader,
        content(),
        true,
        TokenFormat::V2,
    )
    .unwrap();
    assert!(view.edit_token.as_bytes().len() > 32);
    assert_eq!(edit_token_rows(&t.path), before);

    let token = view.edit_token.clone();
    let request = SaveRequest {
        request_id: RequestId([42; 32]),
        content_id: content(),
        command: Command::Edit {
            token: token.clone(),
            fields: body("v2 edit"),
        },
    };
    let saved = app::save(&mut t.store, &mut t.host, &reader, &request).unwrap();
    assert!(saved.edit_token.as_bytes().len() > 32);
    assert_eq!(edit_token_rows(&t.path), before);

    t.restart();
    let request2 = SaveRequest {
        request_id: RequestId([43; 32]),
        content_id: content(),
        command: Command::Edit {
            token: token.clone(),
            fields: body("after restart"),
        },
    };
    let saved2 = app::save(&mut t.store, &mut t.host, &reader, &request2).unwrap();
    assert!(saved2.edit_token.as_bytes().len() > 32);

    // The same request returns the stored receipt, not a new update.
    let replayed = app::save(&mut t.store, &mut t.host, &reader, &request2).unwrap();
    assert_eq!(replayed.update_id, saved2.update_id);
    assert_eq!(replayed.edit_token, saved2.edit_token);

    let mut tampered = saved.edit_token.clone();
    let last = tampered.0.len() - 1;
    tampered.0[last] ^= 0xff;
    assert!(matches!(
        app::save(
            &mut t.store,
            &mut t.host,
            &reader,
            &SaveRequest {
                request_id: RequestId([44; 32]),
                content_id: content(),
                command: Command::Edit {
                    token: tampered,
                    fields: body("tampered"),
                },
            },
        ),
        Err(Error::InvalidToken)
    ));

    let (_, reader) = app::issue_app(
        &mut t.store,
        &mut t.host,
        Actor::Owner,
        read_write(),
        i64::MAX,
    )
    .unwrap();
    t.host.now += 31 * 24 * 60 * 60 * 1_000_000;
    let expired = app::save(
        &mut t.store,
        &mut t.host,
        &reader,
        &SaveRequest {
            request_id: RequestId([45; 32]),
            content_id: content(),
            command: Command::Edit {
                token,
                fields: body("expired"),
            },
        },
    );
    assert!(matches!(expired, Err(Error::TokenExpired)), "{expired:?}");
}

#[test]
fn v22_receipts_survive_the_fk_rebuild() {
    let mut t = Test::new();
    t.create();
    let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    let (rows, request): (i64, Vec<u8>) = db
        .query_row(
            "SELECT COUNT(*), request FROM request_results LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rows, 1);
    db.execute_batch(
        "PRAGMA foreign_keys=OFF;
         CREATE TABLE rr_old (
             app_id BLOB NOT NULL REFERENCES apps(app_id),
             request_id BLOB NOT NULL CHECK(length(request_id)=32),
             request BLOB NOT NULL,
             update_id BLOB NOT NULL REFERENCES accept_log(update_id),
             snapshot_token BLOB NOT NULL REFERENCES edit_tokens(token),
             return_view INTEGER NOT NULL CHECK(return_view IN (0,1)),
             created_at INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY(app_id, request_id));
         INSERT INTO rr_old SELECT * FROM request_results;
         DROP TABLE request_results;
         ALTER TABLE rr_old RENAME TO request_results;
         DROP TABLE edit_token_key;
         PRAGMA user_version=22;",
    )
    .unwrap();
    let fks: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM pragma_foreign_key_list('request_results') WHERE \"table\"='edit_tokens'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fks, 1);
    drop(db);

    t.restart();
    let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 25);
    let key_len: i64 = db
        .query_row(
            "SELECT length(key) FROM edit_token_key WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(key_len, 32);
    let fks: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM pragma_foreign_key_list('request_results') WHERE \"table\"='edit_tokens'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(fks, 0);
    let (rows, after): (i64, Vec<u8>) = db
        .query_row(
            "SELECT COUNT(*), request FROM request_results LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rows, 1);
    assert_eq!(after, request);
}

#[test]
fn snapshots_omit_the_token_key_and_reopen_regenerates_it() {
    let mut t = Test::new();
    t.create();
    let snapshot = t.path.join("snapshot.db");
    harmion_store_sqlite::snapshot_database(&t.path.join("node.db"), &snapshot).unwrap();
    let db = rusqlite::Connection::open(&snapshot).unwrap();
    let key_tables: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='edit_token_key'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(key_tables, 0);
    drop(db);

    let db = rusqlite::Connection::open(&snapshot).unwrap();
    for table in [
        "search_fields",
        "search_field_grams",
        "search_index_meta",
        "search_bodies",
        "search_sessions",
        "search_results",
        "search_cursors",
        "query_sessions",
        "query_basis",
        "query_cursors",
    ] {
        let count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "backup leaked table {table}");
    }
    drop(db);

    let mut reopened = SqliteStore::open(&snapshot, identity()).unwrap();
    let rebuilt: i64 = rusqlite::Connection::open(&snapshot)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM search_fields", [], |row| row.get(0))
        .unwrap();
    assert!(rebuilt > 0);
    let key = reopened.transaction(|tx| tx.edit_token_key()).unwrap();
    assert_eq!(key.len(), 32);
    assert!(key.iter().any(|byte| *byte != 0));
    let sessions = harmion_node::search::Sessions::default();
    let page = harmion_node::search::start(
        &sessions,
        &mut reopened,
        &mut t.host,
        &t.admin,
        "base",
        None,
        &Condition::And(Vec::new()),
        10,
    )
    .unwrap();
    assert_eq!(page.items.len(), 1);
}

#[test]
fn batch_permission_token_and_receipt_survive_restart() {
    use harmion_protocol::batch::{BatchOperation, SaveBatch, encode_save_batch};
    let mut t = Test::new();
    let (app_id, writer) = t.issue(Grants {
        write: Some(wiki()),
        ..Grants::default()
    });
    let mut batch = SaveBatch {
        request_id: RequestId([99; 32]),
        operations: vec![
            BatchOperation {
                content_id: ContentId([41; 32]),
                command: create_request(1).command,
            },
            BatchOperation {
                content_id: ContentId([42; 32]),
                command: Command::Create {
                    fields: body("outside filter"),
                },
            },
        ],
    };
    let send = |t: &mut Test, batch: &SaveBatch| {
        app::save_batch(
            &mut t.store,
            &mut t.host,
            &writer,
            &encode_save_batch(batch).unwrap(),
            TokenFormat::V2,
        )
    };
    assert!(
        matches!(send(&mut t,&batch), Err(Error::BatchOperation {index:1,source}) if matches!(*source,Error::Forbidden))
    );
    t.restart();
    assert_eq!(t.count(), 0);
    assert!(
        t.store
            .transaction(|tx| tx.request(app_id, batch.request_id))
            .unwrap()
            .is_none()
    );
    batch.operations[1].command = create_request(1).command;
    let (created, inserted) = send(&mut t, &batch).unwrap();
    assert!(inserted);
    assert!(created.iter().all(|item| item.edit_token.len() > 64));
    let single = SaveRequest {
        request_id: batch.request_id,
        content_id: ContentId([43; 32]),
        command: create_request(1).command,
    };
    assert!(matches!(
        app::save(&mut t.store, &mut t.host, &writer, &single),
        Err(Error::RequestIdReuse)
    ));
    t.restart();
    let (replayed, inserted) = send(&mut t, &batch).unwrap();
    assert!(!inserted);
    assert_eq!(
        serde_json::to_value(created).unwrap(),
        serde_json::to_value(replayed).unwrap()
    );
    assert_eq!(t.count(), 2);
    batch.request_id = RequestId([100; 32]);
    batch.operations[0].content_id = ContentId([44; 32]);
    batch.operations[1].command = Command::Delete {
        token: [0; 32].into(),
    };
    assert!(
        matches!(send(&mut t,&batch),Err(Error::BatchOperation {index:1,source}) if matches!(*source,Error::TokenExpired))
    );
    assert_eq!(t.count(), 2);
}

#[test]
fn batch_process_exit_at_commit_boundary() {
    use harmion_node::storage::Transaction;
    use harmion_protocol::batch::{BatchOperation, SaveBatch, encode_save_batch};
    const DB: &str = "HARMION_BATCH_CRASH_TEST_DB";
    const BEFORE: &str = "HARMION_BATCH_CRASH_TEST_BEFORE_COMMIT";
    struct ExitAtCommit(SqliteStore, bool);
    impl Store for ExitAtCommit {
        fn transaction<T>(
            &mut self,
            f: impl FnOnce(&mut dyn Transaction) -> Result<T, Error>,
        ) -> Result<T, Error> {
            self.0.transaction(|tx| {
                let value = f(tx)?;
                if self.1 {
                    std::process::exit(71);
                }
                Ok(value)
            })?;
            std::process::exit(72);
        }
    }
    let bytes = encode_save_batch(&SaveBatch {
        request_id: RequestId([101; 32]),
        operations: (1..=2)
            .map(|i| BatchOperation {
                content_id: ContentId([i; 32]),
                command: create_request(i).command,
            })
            .collect(),
    })
    .unwrap();
    if let Some(path) = std::env::var_os(DB) {
        let db = SqliteStore::open(path, identity()).unwrap();
        let secret = std::env::var("HARMION_BATCH_TEST_CREDENTIAL").unwrap();
        let mut store = ExitAtCommit(db, std::env::var_os(BEFORE).is_some());
        let mut host = TestHost {
            next: 1_000_000_000,
            now: 101,
        };
        app::save_batch(
            &mut store,
            &mut host,
            Credential::from_bytes(harmion_protocol::unhex(&secret).unwrap()),
            &bytes,
            TokenFormat::V1,
        )
        .unwrap();
        unreachable!();
    }
    let mut t = Test::new();
    for before in [true, false] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "tokens_batch::batch_process_exit_at_commit_boundary",
            ])
            .env(DB, t.path.join("node.db"))
            .env(
                "HARMION_BATCH_TEST_CREDENTIAL",
                harmion_protocol::hex(t.admin.expose_bytes()),
            );
        if before {
            child.env(BEFORE, "1");
        }
        assert_eq!(
            child.status().unwrap().code(),
            Some(if before { 71 } else { 72 })
        );
        t.restart();
        assert_eq!(t.count(), if before { 0 } else { 2 });
    }
    let (items, inserted) =
        app::save_batch(&mut t.store, &mut t.host, &t.admin, &bytes, TokenFormat::V1).unwrap();
    assert!(!inserted);
    assert_eq!(items.len(), 2);
    assert_eq!(t.count(), 2);
}

#[test]
fn batch_history_limit_is_shared_between_items() {
    use harmion_protocol::batch::{BatchOperation, SaveBatch, encode_save_batch};
    let mut t = Test::new();
    let first = create_request(1);
    let second = SaveRequest {
        content_id: ContentId([37; 32]),
        ..create_request(2)
    };
    let mut operations = Vec::new();
    for request in [first, second] {
        let result = app::save(&mut t.store, &mut t.host, &t.admin, &request).unwrap();
        operations.push(BatchOperation {
            content_id: request.content_id,
            command: Command::Edit {
                token: result.edit_token,
                fields: body("edited"),
            },
        });
    }
    // The last Content alone fits exactly. Its opaque bytes must never reach the
    // decoder once the first Content has consumed some of the history budget.
    let db = rusqlite::Connection::open(t.path.join("node.db")).unwrap();
    db.execute(
        "UPDATE accept_log SET bytes=zeroblob(?1) WHERE seq=2",
        [i64::try_from(app::MAX_CONTENT_HISTORY_BYTES).unwrap()],
    )
    .unwrap();
    let bytes = encode_save_batch(&SaveBatch {
        request_id: RequestId([91; 32]),
        operations,
    })
    .unwrap();
    assert!(
        matches!(app::save_batch(&mut t.store,&mut t.host,&t.admin,&bytes,TokenFormat::V1),
        Err(Error::BatchOperation { index:1, source }) if matches!(*source,Error::ResponseTooLarge))
    );
    let high = t.store.transaction(|tx| tx.accepted_high()).unwrap();
    assert_eq!(high, 2);
}
