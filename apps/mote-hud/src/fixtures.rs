use super::*;

pub(super) fn bench_model(count: usize) -> Model {
    let fixture = fixture_model();
    let base = fixture
        .captures
        .first()
        .cloned()
        .expect("the fixture has at least one capture");
    let now = now_micros().unwrap_or(0);
    let mut model = fixture;
    model.captures.clear();
    for index in 0..count {
        let mut capture = base.clone();
        capture.id = format!("{:064x}", index + 1);
        capture.body = format!(
            "bench capture {index} 本文は表示幅の確認用に少し長くしておく。二行目にもなる。"
        );
        capture.created_at_micros = Some(now - index as i64 * 60_000_000);
        model.captures.push(capture);
    }
    model
}

pub(super) fn bench_list(count: usize) {
    let model = bench_model(count);
    let ui = UiState::new();
    ui.scroll_y.set(4000.0);
    let started = Instant::now();
    let width = SURFACE_W as u32;
    let height = SURFACE_H as u32;
    anti_webui::app::headless::render_png("target/hud-bench.png", width, height, 1.0, || {
        surface(static_panel(&model, ui))
    })
    .expect("the benchmark render");
    println!("{count} captures rendered in {:?}", started.elapsed());
}

// ---------------------------------------------------------------------------
// Fixture for `--snapshot`
// ---------------------------------------------------------------------------

pub(super) fn fixture_model() -> Model {
    let views = [
        fixture_view(
            0x11,
            "明日の打ち合わせ、資料は共有済み。先方の希望で14時からに変更。",
            "2026-11-27 12:31",
            false,
            None,
            false,
        ),
        fixture_view(
            0x22,
            "購買リストの件、Wi-Fiルーターの型番を確認する。旧宅の回線はまだ生きているので、解約のタイミングも決める。候補は二つ。Aは6E対応、Bは7対応で少し高い。部屋の広さなら6Eで足りそうだが…",
            "2026-11-27 11:58",
            false,
            None,
            true,
        ),
        fixture_view(
            0x33,
            "購買リストのレビュー、木曜の午前に入れる。旧宅の鍵の返却、回線の解約、ルーターの設置場所を同じ日にまとめる。立ち会いが必要なら平日。月末は混むので避ける。候補は A: XX-6E / B: XX-7。",
            "2026-11-27 10:20",
            false,
            None,
            false,
        ),
        fixture_view(
            0x44,
            "429のときのリトライ間隔、指数バックオフでよさそう。",
            "2026-11-27 09:12",
            false,
            Some("11".repeat(32).as_str()),
            false,
        ),
        fixture_view(
            0x55,
            "Moteデスクトップの一覧性、吹き出しをやめて時刻を固定する案。",
            "2026-11-27 08:40",
            true,
            None,
            false,
        ),
        fixture_view(
            0x66,
            "Rustのnon_exhaustive、外部crateのenumに付けると…",
            "2026-11-26 23:40",
            false,
            None,
            false,
        ),
        fixture_view(
            0x77,
            "音声入力のテストメモ。静かな部屋では十分だけど、歩きながらだと固有名詞が弱い。…",
            "2026-11-26 22:10",
            false,
            None,
            false,
        ),
        fixture_view(
            0x88,
            "オフラインで書いたメモ。接続したら送る。",
            "2026-11-26 19:42",
            false,
            None,
            false,
        ),
    ];
    let captures = views
        .iter()
        .filter_map(|view| Capture::from_view(view).ok())
        .collect();
    Model {
        gallery: None,
        photo_commands: Default::default(),
        captures,
        pending: Vec::new(),
        status: Status::Connected,
        last_sync: Some(now_micros().unwrap_or(0)),
        error: None,
        error_seq: 0,
        error_at: None,
        error_attempts: 0,
        from_cache: false,
        wiki_pending: false,
        wiki_granted: true,
        settings: mote_core::settings::fallback_settings(),
        wiki_message: None,
        wiki_message_seq: 0,
        search: Default::default(),
    }
}

pub(super) fn fixture_view(
    seed: u8,
    body: &str,
    at: &str,
    pinned: bool,
    reply_to: Option<&str>,
    session_open: bool,
) -> serde_json::Value {
    let at = fixture_time(at);
    let mut attributes = vec![json!({
        "namespace": "capture",
        "key": "created_at_micros",
        "value": at,
    })];
    if pinned {
        attributes.push(json!({"namespace": "capture", "key": "pinned", "value": true}));
    }
    if let Some(reply_to) = reply_to {
        attributes.push(json!({"namespace": "capture", "key": "reply_to", "value": reply_to}));
    }
    if session_open {
        attributes.push(json!({"namespace": "capture", "key": "session_open", "value": true}));
    }
    json!({
        "content": {
            "id": format!("{seed:02x}{:062x}", 0),
            "body": body,
            "kinds": ["capture"],
            "attributes": attributes,
        },
        "conflicts": [],
        "deletion_conflict": false,
    })
}

pub(super) fn fixture_time(value: &str) -> i64 {
    let parsed = time::PrimitiveDateTime::parse(
        value,
        time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]"),
    )
    .expect("the fixture time");
    parsed
        .assume_offset(UtcOffset::from_hms(9, 0, 0).unwrap())
        .unix_timestamp()
        * 1_000_000
}

pub(super) fn local_at(micros: i64) -> OffsetDateTime {
    let utc = OffsetDateTime::from_unix_timestamp(micros.div_euclid(1_000_000))
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    utc.to_offset(UtcOffset::local_offset_at(utc).unwrap_or(UtcOffset::UTC))
}

/// Resolve a local wall-clock time with the offset in force at that instant.
/// The first guess uses the offset at the same UTC time; the second pass lets
/// a date on the other side of a DST transition settle on the right offset.
pub(super) fn local_naive(naive: time::PrimitiveDateTime) -> OffsetDateTime {
    let first = UtcOffset::local_offset_at(naive.assume_utc()).unwrap_or(UtcOffset::UTC);
    let second = UtcOffset::local_offset_at(naive.assume_offset(first)).unwrap_or(first);
    naive.assume_offset(second)
}

pub(super) fn hhmm(micros: i64) -> String {
    let at = local_at(micros);
    format!("{:02}:{:02}", at.hour(), at.minute())
}

pub(super) fn date_label(at: OffsetDateTime) -> String {
    let weekday = match at.weekday() {
        Weekday::Monday => "月",
        Weekday::Tuesday => "火",
        Weekday::Wednesday => "水",
        Weekday::Thursday => "木",
        Weekday::Friday => "金",
        Weekday::Saturday => "土",
        Weekday::Sunday => "日",
    };
    format!("{}月{}日（{weekday}）", at.month() as u8, at.day())
}
