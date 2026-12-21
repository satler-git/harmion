use harmion_domain::{ClusterId, NodeId};
use harmion_node::storage::{Identity, OriginalStream, Store};
use harmion_protocol::LogEpoch;
use harmion_store_sqlite::SqliteStore;
use std::path::PathBuf;

const CLUSTER: ClusterId = ClusterId([1; 32]);

fn path(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("harmion-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir(&path).unwrap();
    path
}

fn store(path: &std::path::Path) -> SqliteStore {
    SqliteStore::open(
        path.join("db"),
        Identity {
            cluster: CLUSTER,
            node: NodeId([1; 32]),
            epoch: LogEpoch([1; 32]),
        },
    )
    .unwrap()
}

#[test]
fn an_abandoned_staged_transfer_is_reclaimed() {
    let path = path("original-staging");
    let mut store = store(&path);
    let stream = OriginalStream {
        peer: NodeId([2; 32]),
        pulling: false,
    };
    let hash = [7; 32];
    store
        .transaction(|tx| {
            tx.stage_original_chunk(stream, &hash, 0, &[9; 16], false)?;
            assert_eq!(tx.original_next_part(stream, &hash)?, 1);
            Ok(())
        })
        .unwrap();

    // Simulate a peer that started a transfer and never returned: its staged row
    // is old and no other part refreshed it.
    let db = rusqlite::Connection::open(path.join("db")).unwrap();
    db.execute("UPDATE original_incoming SET updated_at=1", [])
        .unwrap();
    drop(db);

    store.gc_tokens(0).unwrap();
    store
        .transaction(|tx| {
            assert_eq!(tx.original_next_part(stream, &hash)?, 0);
            Ok(())
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn a_legacy_staged_transfer_is_backfilled_and_then_reclaimed() {
    let path = path("original-staging-legacy");
    let stream = OriginalStream {
        peer: NodeId([2; 32]),
        pulling: false,
    };
    let hash = [7; 32];
    // Write a row into a database from before the retention column existed.
    {
        let _ = store(&path);
        let db = rusqlite::Connection::open(path.join("db")).unwrap();
        db.execute_batch("ALTER TABLE original_incoming DROP COLUMN updated_at;")
            .unwrap();
        db.execute(
            "INSERT INTO original_incoming(sender,hash,part,bytes) VALUES (?1,?2,0,?3)",
            rusqlite::params![stream.storage_key(), hash, vec![9u8; 16]],
        )
        .unwrap();
    }
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64;
    let mut store = store(&path);
    let db = rusqlite::Connection::open(path.join("db")).unwrap();
    let stamped: i64 = db
        .query_row("SELECT updated_at FROM original_incoming", [], |row| {
            row.get(0)
        })
        .unwrap();
    // The migration stamped the abandoned row instead of leaving it at 0.
    assert!(stamped >= before, "not backfilled: {stamped} < {before}");
    // Once the staging deadline passes, GC reclaims it.
    db.execute("UPDATE original_incoming SET updated_at=1", [])
        .unwrap();
    drop(db);
    store.gc_tokens(0).unwrap();
    store
        .transaction(|tx| {
            assert_eq!(tx.original_next_part(stream, &hash)?, 0);
            Ok(())
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn a_zero_stamped_staging_row_is_backfilled_on_reopen() {
    let path = path("original-staging-zero");
    let stream = OriginalStream {
        peer: NodeId([2; 32]),
        pulling: false,
    };
    let hash = [7; 32];
    // Simulate a database where the column exists but an earlier migration left a
    // row with the default timestamp 0 (ALTER committed, UPDATE did not).
    {
        let _ = store(&path);
        let db = rusqlite::Connection::open(path.join("db")).unwrap();
        db.execute(
            "INSERT INTO original_incoming(sender,hash,part,bytes,updated_at) VALUES (?1,?2,0,?3,0)",
            rusqlite::params![stream.storage_key(), hash, vec![9u8; 16]],
        )
        .unwrap();
    }
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as i64;
    let mut store = store(&path);
    let db = rusqlite::Connection::open(path.join("db")).unwrap();
    let stamped: i64 = db
        .query_row(
            "SELECT updated_at FROM original_incoming WHERE hash=?1",
            rusqlite::params![hash],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stamped >= before, "zero row was not backfilled: {stamped}");
    db.execute("UPDATE original_incoming SET updated_at=1", [])
        .unwrap();
    drop(db);
    store.gc_tokens(0).unwrap();
    store
        .transaction(|tx| {
            assert_eq!(tx.original_next_part(stream, &hash)?, 0);
            Ok(())
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&path);
}

#[test]
fn a_stale_transfer_is_reclaimed_as_a_whole() {
    let path = path("original-staging-group");
    let mut store = store(&path);
    let stream = OriginalStream {
        peer: NodeId([2; 32]),
        pulling: false,
    };
    let hash = [7; 32];
    store
        .transaction(|tx| {
            for part in 0..3u32 {
                tx.stage_original_chunk(stream, &hash, part, &[9; 16], false)?;
            }
            assert_eq!(tx.original_next_part(stream, &hash)?, 3);
            Ok(())
        })
        .unwrap();
    // Half the parts look stale, half fresh. A row-wise GC would delete the stale
    // prefix and leave `original_next_part` = 1, a gap that wedges the resume
    // (SR-4); the whole (sender, hash) transfer must be kept or reclaimed.
    let db = rusqlite::Connection::open(path.join("db")).unwrap();
    db.execute(
        "UPDATE original_incoming SET updated_at=1 WHERE part < 2",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE original_incoming SET updated_at=9999999999999999 WHERE part >= 2",
        [],
    )
    .unwrap();
    drop(db);
    store.gc_tokens(0).unwrap();
    store
        .transaction(|tx| {
            assert_eq!(tx.original_next_part(stream, &hash)?, 3);
            Ok(())
        })
        .unwrap();
    let _ = std::fs::remove_dir_all(&path);
}
