# 検索本文インデックスの移行と Mote の起動画面

状態: 記録
対象: SQLite の検索本文インデックスが欠けた既存ノード、Mote Android の接続中の起動画面
最終更新: 2026-12-02
正となる実装: `crates/store-sqlite/src/lib.rs`、`crates/store-sqlite/src/query.rs`、`android/mote/src/main/java/org/harmion/mote/MoteScreen.kt`

## 1. 背景

0.2.0 は `c47b971`（feat(store): index bodies and titles for full-text search）で
`search_bodies` を FTS5 の本文索引として追加した。作成は `query::initialize()` に置かれ、
この関数は `version < 6` の新規作成・移行でしか呼ばれない。既存のノードは
`user_version=19` で起動するため初期化を通らず、`search_contents` など他の検索表だけが
存在して `search_bodies` が欠けた。

書き込みは `put_search_projection` で本文索引を更新するので、App API の save は
`no such table: search_bodies` で失敗し、HTTP 500 `internal_error` になった。読み取りの
`get` と購読は通るため「同期は動いているが操作だけできない」ように見えた。実際には
Peer からの `accept_records` も同じ経路を通るため、`sync-status` に `storage_error` が
残っていた。競合解決も書き込みなので同じく失敗した。

Mote Android は起動直後の `!ready && !snapshotLoaded && !cacheLoaded` で全画面の
`ConnectionStatus` を表示してホームを描画しなかった。接続中でも入力欄ごと消えるため、
下書きを端末に保存できず、20秒の watchdog と自動再接続の間その画面が残った。

## 2. 修正

### 2.1 SQLite の schema version 20

- `query::ensure_bodies()` で `search_bodies` を `IF NOT EXISTS` で作成する。
- `query::backfill_bodies()` で materialized graph から本文索引を作り直す。
  索引は projection なので全件の置き換えでよい。可視 Content だけを入れ、削除済みは入れない。
- 移行は既存の `version < 20` 判定で一度だけ実行し、`user_version=20` を同じ transaction で書く。
- `SqliteStore::open` と `restore_backup` の受理する version の上限を 20 にした。
- 既存 DB のコピーで、移行後の save が成功し、`search_bodies` が backfill されることを確認した。

### 2.2 Mote の起動画面

- 全画面の `ConnectionStatus` は承認待ち（`NeedsApproval` / `Approving`）だけに残した。
- `Loading` / `Unavailable` / `Failed` はホームを表示し、入力欄を出す。送信と一覧の変更は
  Ready まで無効のまま、下書きだけを端末に保存できる。
- 一覧がまだ無い間は中央に「接続しています」または「Harmion に未接続」を出す。
  キャッシュがある場合は従来どおりフィルタごとの空表示を使う。
- 接続・再接続の入口はヘッダーと `CachedReconnectChip` が持つ。

## 3. 検証

- `cargo test -p harmion-store-sqlite --locked`（新規 `an_existing_database_gains_the_body_index_on_open` を含む）
- `cargo test --workspace --locked`、`cargo clippy --workspace --all-targets`、`cargo fmt --all -- --check`
- `gradle :mote:assembleDebug :mote:testDebugUnitTest :mote:lintDebug`
- 実ノードのスナップショット（`user_version=19`、`search_bodies` なし）で
  `harmion create` が成功し、`user_version=20` と backfill を確認した。

## 4. 残り

- 稼働中の `harmiond` は新しいバイナリで再起動するまで移行しない。Android ノードも
  更新後の次回起動で移行する。
- version 6 の DB は `initialize_version_refs` の既存の `CREATE TABLE` 前提が残る。
  現行の配布済みノードは version 19 なので、この経路は未検証のまま。
