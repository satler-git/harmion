//! Reproducible 10,000-page / ~50 MB Search benchmark.
//!
//! Usage:
//!   cargo run --release -p harmion-store-sqlite --example search_bench -- [pages] [body_mb] [iterations]
//!
//! The example seeds Content through the real App save path, measures first
//! page `search` latency over body/title/aliases fields, then forces a search
//! index rebuild and reports its time. The temporary database is removed.

use harmion_domain::{AttributeValue, ContentId, Field, Value};
use harmion_node::{
    Error,
    access::Credential,
    application::{self as app, Host},
    search as node_search,
};
use harmion_protocol::{Command, RequestId, SaveRequest, query::Condition, search::SearchField};
use harmion_store_sqlite::SqliteStore;
use std::{collections::BTreeMap, error::Error as StdError, path::PathBuf, time::Instant};

struct BenchHost {
    next: u64,
    now: i64,
}

impl Host for BenchHost {
    fn random_bytes(&mut self) -> Result<[u8; 32], Error> {
        self.next += 1;
        let mut bytes = [0u8; 32];
        bytes[24..].copy_from_slice(&self.next.to_be_bytes());
        Ok(bytes)
    }

    fn now_micros(&self) -> i64 {
        self.now
    }
}

fn id_from_index(index: u64) -> [u8; 32] {
    let mut id = [0u8; 32];
    id[24..].copy_from_slice(&index.to_be_bytes());
    id
}

fn make_body(index: usize, target_body_bytes: usize) -> String {
    const FILLER: &str = "山 川 海 空 木 花 鳥 風 雨 雪 光 影 道 橋 家 町 散歩 記録 予定 写真 音楽 料理 旅行 読書 仕事 生活 ";
    let mut body = String::with_capacity(target_body_bytes + 128);
    while body.len() < target_body_bytes {
        body.push_str(FILLER);
    }
    if index == 4242 {
        body.push_str(" unicornproject ");
    }
    if index.is_multiple_of(100) {
        body.push_str(" 東京 ");
    }
    if index.is_multiple_of(50) {
        body.push_str(" 検索 ");
    }
    if index.is_multiple_of(20) {
        body.push_str(" searchable benchmark ");
    }
    if index.is_multiple_of(25) {
        body.push_str(" Maße ");
    }
    body
}

fn make_title(index: usize) -> String {
    let mut title = format!("ページ {index}");
    if index == 4242 {
        title.push_str(" unicornproject");
    }
    if index.is_multiple_of(100) {
        title.push_str(" 東京");
    }
    if index.is_multiple_of(50) {
        title.push_str(" 検索");
    }
    if index.is_multiple_of(20) {
        title.push_str(" searchable benchmark");
    }
    if index.is_multiple_of(25) {
        title.push_str(" Maße");
    }
    title
}

fn open_store(path: &PathBuf) -> Result<SqliteStore, Box<dyn StdError>> {
    let identity = harmion_node::storage::Identity {
        cluster: harmion_domain::ClusterId([1; 32]),
        node: harmion_domain::NodeId([2; 32]),
        epoch: harmion_protocol::LogEpoch([3; 32]),
    };
    Ok(SqliteStore::open(path, identity)?)
}

fn percentile(sorted: &[f64], percentile: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * percentile).round() as usize;
    sorted[index]
}

fn main() -> Result<(), Box<dyn StdError>> {
    let mut args = std::env::args().skip(1);
    let pages: usize = args
        .next()
        .map(|value| value.parse())
        .transpose()?
        .unwrap_or(10_000);
    let body_mb: usize = args
        .next()
        .map(|value| value.parse())
        .transpose()?
        .unwrap_or(50);
    let iterations: usize = args
        .next()
        .map(|value| value.parse())
        .transpose()?
        .unwrap_or(20);
    let target_body_bytes = (body_mb * 1024 * 1024) / pages.max(1);

    let dir = std::env::temp_dir().join(format!(
        "harmion-search-bench-{}-{}",
        std::process::id(),
        pages
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("node.db");
    let mut host = BenchHost {
        next: 0,
        now: 1_000_000,
    };
    let mut store = open_store(&path)?;
    let (_, admin): (_, Credential) =
        app::bootstrap_admin(&mut store, &mut host, 1_000_000_000_000)?;

    let seed_start = Instant::now();
    for index in 0..pages {
        let id = id_from_index(index as u64 + 1);
        let mut fields: BTreeMap<Field, Value> = BTreeMap::new();
        fields.insert(
            Field::Body,
            Value::Body(make_body(index, target_body_bytes)),
        );
        fields.insert(Field::Kind("wiki".into()), Value::Kind(true));
        fields.insert(
            Field::Attribute {
                namespace: "wiki".into(),
                key: "title".into(),
            },
            Value::Attribute(AttributeValue::String(make_title(index))),
        );
        fields.insert(
            Field::Attribute {
                namespace: "wiki".into(),
                key: "aliases".into(),
            },
            Value::Attribute(AttributeValue::Array(vec![AttributeValue::String(
                format!("alias {index}"),
            )])),
        );
        let request = SaveRequest {
            request_id: RequestId(id),
            content_id: ContentId(id),
            command: Command::Create { fields },
        };
        app::save(&mut store, &mut host, &admin, &request)?;
    }
    let seed_elapsed = seed_start.elapsed();
    drop(store);

    let reopen_start = Instant::now();
    let mut store = open_store(&path)?;
    let reopen_elapsed = reopen_start.elapsed();

    let title = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "title".into(),
    };
    let aliases = SearchField::Attribute {
        namespace: "wiki".into(),
        key: "aliases".into(),
    };
    let fields = [title, aliases, SearchField::Body];
    let condition = Condition::And(Vec::new());
    let queries: Vec<(&str, &str)> = vec![
        ("rare exact", "unicornproject"),
        ("2-char ja", "東京"),
        ("2-char ja common", "検索"),
        ("exact latin", "searchable"),
        ("casefold", "MASSE"),
        ("typo transposition", "benchmrak"),
        ("typo transposition 2", "searchabel"),
        ("multi-term", "東京 検索"),
        ("1-char broad", "山"),
    ];

    println!(
        "dataset: pages={pages}, target body={} MiB (actual approx {} MiB), iterations={iterations}",
        body_mb,
        pages.saturating_mul(target_body_bytes) / (1024 * 1024)
    );
    println!("seed: {:.1} ms", seed_elapsed.as_secs_f64() * 1000.0);
    println!(
        "reopen (no rebuild): {:.1} ms",
        reopen_elapsed.as_secs_f64() * 1000.0
    );
    println!();
    println!("query latency (first page, limit=32, fields=[wiki.title, wiki.aliases, body]):");
    for (label, text) in &queries {
        for _ in 0..2 {
            let sessions = node_search::Sessions::default();
            let _ = node_search::start(
                &sessions,
                &mut store,
                &mut host,
                &admin,
                text,
                Some(&fields),
                &condition,
                32,
            );
        }
        let mut samples = Vec::with_capacity(iterations);
        let mut first_page_items = 0usize;
        let mut has_next = false;
        let mut error_text = String::new();
        for _ in 0..iterations {
            let sessions = node_search::Sessions::default();
            let started = Instant::now();
            let result = node_search::start(
                &sessions,
                &mut store,
                &mut host,
                &admin,
                text,
                Some(&fields),
                &condition,
                32,
            );
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
            match result {
                Ok(page) => {
                    first_page_items = page.items.len();
                    has_next = page.next.is_some();
                }
                Err(error) => {
                    error_text = format!("{error:?}");
                }
            }
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        let p50 = percentile(&samples, 0.50);
        let p95 = percentile(&samples, 0.95);
        let p99 = percentile(&samples, 0.99);
        let max = samples.last().copied().unwrap_or(0.0);
        let outcome = if error_text.is_empty() {
            format!("items={first_page_items}, next={has_next}")
        } else {
            format!("ERR {error_text}")
        };
        println!(
            "  {label:20} text={text:15} p50={p50:7.2} ms p95={p95:7.2} ms p99={p99:7.2} ms max={max:7.2} ms  {outcome}"
        );
    }

    // Force a full derived-index rebuild on the next open and measure it.
    drop(store);
    {
        let sql = rusqlite::Connection::open(&path)?;
        sql.execute_batch(
            "DROP TABLE search_field_grams;
             DROP TABLE search_fields;
             DROP TABLE search_index_meta;",
        )?;
    }
    let rebuild_start = Instant::now();
    let mut store = open_store(&path)?;
    let rebuild_elapsed = rebuild_start.elapsed();
    let sessions = node_search::Sessions::default();
    let rebuilt = node_search::start(
        &sessions,
        &mut store,
        &mut host,
        &admin,
        "unicornproject",
        Some(&fields),
        &condition,
        32,
    )?;
    println!();
    println!(
        "rebuild on open: {:.1} ms (verify rare result items={})",
        rebuild_elapsed.as_secs_f64() * 1000.0,
        rebuilt.items.len()
    );

    let db = rusqlite::Connection::open(&path)?;
    let fields_count: i64 = db.query_row("SELECT COUNT(*) FROM search_fields", [], |r| r.get(0))?;
    let grams_count: i64 =
        db.query_row("SELECT COUNT(*) FROM search_field_grams", [], |r| r.get(0))?;
    let db_bytes = std::fs::metadata(&path)?.len();
    println!(
        "index: search_fields rows={fields_count}, search_field_grams rows={grams_count}, db file={:.1} MiB",
        db_bytes as f64 / (1024.0 * 1024.0)
    );
    drop(db);
    drop(store);
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
