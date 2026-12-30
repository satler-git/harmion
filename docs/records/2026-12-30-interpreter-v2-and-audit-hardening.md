# Interpreter v2 完了と敵対的監査修正（2026-12-30）

状態: 記録
対象: Interpreter v2（B1〜B9b・監査①②）、Sync/Worker DO・Security・Android・Folio Desktop の敵対的監査修正
最終更新: 2026-12-30
正となる実装: [interpreter-v2.md](../../contracts/interpreter-v2.md)、[crates/node/src/interpreter](../../crates/node/src/interpreter)、[crates/net-native/src/interpreter](../../crates/net-native/src/interpreter)、[deploy/cloudflare/src/worker.js](../../deploy/cloudflare/src/worker.js)、[android/sdk](../../android/sdk)、[apps/wiki-gui](../../apps/wiki-gui)

## 経緯

2026-12-30 に `main`（`955f6cb` Merge `feat/interpreter-v2`）へ Interpreter v2 の完成・統合接続 v3・敵対的監査修正を合流した。Interpreter は v1 の「呼び出し元が編集トークン付き Content スナップショットを押し込む方式」を廃止し、capability 委譲・読み取り専用・パターン認可・名前単位の tombstone を持つ v2 へ一斉に移行した。契約は [interpreter-v2.md](../../contracts/interpreter-v2.md)、旧 v1 は [interpreter-v1.md](../../contracts/interpreter-v1.md) に記録として残す。

## Interpreter v2（B1〜B9b・監査①②）

- プロトコル型・保存層を v2 に移行した（schema v26）。名前空間パターン（`provide_patterns` / `call_patterns`）、`reads` の `Read<Filter>` 部分集合検査、`revoked` tombstone、統合接続 v3 を実装した。主なコミットは `c42d52b`（protocol）、`328a7c7`（store-sqlite）、`631f39b`（node registry/connect）、`a827457`（net-native App API / Provider WS v2）。
- クライアントと各アプリを接続した。`cfa0c00`（Rust client / client-ffi と RefreshGate）、`4fffa8b`（CLI/TUI）、`884cc33`（wiki-server の built-in Provider・単一 WS 多重化・ローカル RPC 橋渡し）、`ac3b2c5`（Folio Desktop の `displays[]`・`no_cache`・キャンセル・409 再取得）、`073423b`（wiki-lsp の manifest 駆動補完・Hover・Signature Help・診断）、`62c6207`（Android の v3 offer・パターン grant・`api_code`・管理画面）、`ef6811a`（Mote の v3 対応）。
- 監査・堅牢化として `77fad99`（移行・tombstone・プロトコル上限）、`c489e9a`（Provider キュー・watch 分離・チャンク検証・RefreshGate）、`4190da2`（GUI 表示・同時実行上限・wiki-server/LSP のライフサイクル）を入れ、`20a2102` で承認画面の untrusted テキスト無害化、tombstone 警告、Android 承認画面の一本化を行った。`8b23baa` で `revoke` の対象確認と UDS テスト経路を揃えた。
- 契約の正本・App API・node-management・owner-auth との整合は `da5bf23` 以降の文書更新で揃えた。本記録の作成時に、`tombstone` の有効条件（同名の `approved` がある間は `false`）、制御文字・bidi 制御文字の拒否範囲、Android 承認画面の委譲明示、`audit_valid` の全チェーン検証を文書へ反映した。

## 敵対的監査修正

- **Sync / iroh / Worker DO**: `e549428` で Peer 入口の署名検証を membership 評価より先にし、DO の `storage.sync()` を失敗時に schema token を回転させるヘルパーへ集約した。`fbb5fc8` で outbound の storage エラーを握りつぶさず伝播し、DDL 初期化を含む書き込みを flush するよう `wrote` を扱った。`bd6330a` で iroh を `harmion/peer/2` 優先・`harmion/peer/1` フォールバックにし、接続上限・再試行・スケジューラを整理した。
- **Security / 管理プレーン**: `0c19991` で OAuth refresh token を厳格単一回転にし、消費済み token の再提示で family 全体を失効させるようにした。restore 後（`enforce=1`・credential 0件）の管理プレーン `owner-enroll` を遮断し、未認証公開エンドポイントのスロット・本文・タイムアウト上限を分離した。`owner_audit` の `audit_valid` は genesis から全チェーンを検証し、表示一覧は最新32件に限る。
- **Android**: `8bc35ca` で SDK の refresh を認証主体ごとのプロセス横断 Mutex で単一飛行にし、TokenStore を IO スレッドで同期 commit、native client・購読・キャッシュのハンドルを `SessionResource` としてセッション close 時に解放するようにした。アプリ側は状態ポーリングを 2秒→10秒→30秒へ適応させ、WorkManager 制約・同期トリガの設定尊重・KeepAlive の単一更新化を入れた。`e3e5d8b` で Folio/Mote のバックグラウンド処理停止と `LinkGraphHandle` の lease 等を修正した。
- **Folio Desktop**: `521654f` で保存・競合リロード・スナップショットカーソル・メタデータ上書きの不具合を修正した。競合後の「読み直す」は新しい revision に加え、同一 revision でもサーバ内容が保存済みと異なれば install し、同一 revision かつ未変更のときだけ「新しい版が見つかりません」とする。`3b6b312` で `editor_proof/` の埋め込みビューと表モジュールを分割した。

## 検証

`main` 合流時点（2026-12-30）のベースライン:

- Rust workspace: 1,993 passed / 1 skipped
- Android: 602 passed
- `perl scripts/check-doc-links.pl`: 995

各修正では重回帰テストを追加した。代表例は `crates/net-native/tests/management_auth.rs`・`app_resume.rs`・`connect_flow.rs`・`iroh_sync.rs`・`transport_reuse.rs`、`crates/worker/tests/worker_store.rs`、`crates/store-sqlite/tests/owner.rs`・`connect.rs`、`crates/runtime/tests/lifecycle.rs`、`apps/wiki-gui/src/folio/tests/mod.rs`、Android の `SessionRefreshTest`・`TokenStoreTest`・`SessionRecoveryTest`・`StatusPollingTest`・`SyncSchedulerTest`・`SyncTriggersTest`・`ApprovalLauncherTest`・`FormatTest`・`InterpreterAdminTest`。検証の記録は [implementation-review.md](implementation-review.md) の R79 以降に残す。

## 関連文書

- [interpreter-v2.md](../../contracts/interpreter-v2.md) — 現行の Interpreter 契約
- [app-api.md](../core/app-api.md) — OAuth・owner-enroll・App API の現行仕様
- [owner-auth.md](../core/owner-auth.md) — 監査チェーンの検証と表示
- [cloudflare.md](../core/cloudflare.md) — Worker/DO の現在の入口と保存境界
- [node/design.md](../apps/node/design.md) — Android の監査修正
- [folio/status.md](../apps/folio/status.md) — Folio の実装状況
