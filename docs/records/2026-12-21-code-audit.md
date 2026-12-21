# コード監査（第2回、2026-12-21）

状態: 記録
対象: リポジトリ全体（`crates/`、`apps/`、`android/`、`contracts/`、`deploy/`、`scripts/`、`.github/workflows/`、`docs/`）
最終更新: 2026-12-21
正となる実装: 監査時点の作業ツリー（HEAD `30c3266`。`android/mote/**` と `docs/**` は編集中の未コミット変更あり）

## 1. 方法と範囲

- 第1回（[2026-12-20-code-audit.md](2026-12-20-code-audit.md)、`AU-` 番号）の翌日に、同じツリー（`30c3266` = 第1回の追加修正後）を領域別に直列で読み直した。
- 14 領域: node の認証・認可（`NA-`）、node のデータ操作（`ND-`）、store-sqlite/runtime（`SR-`）、protocol/domain（`PD-`）、net-native（`NN-`）、worker/deploy（`WD-`）、クライアント・FFI（`CF-`）、daemon/cli/admin/mote（`AC-`）、mote-hud/wiki 系（`AM-`）、Android app/sdk/folio（`AA-`）、リポジトリ衛生（`HY-`）。
- 静的読解が主。加えて `cargo fmt` / `clippy` / `nextest`、`design_checks` 11 本、一部は担当が一時テストで実測した（`SR-1`、`NA-1`、`NA-2`、`WD-1`、`WD-2`）。
- 第1回の `AU-01`〜`AU-38` と [implementation-review.md](implementation-review.md) の `R01`〜`R79`、[2026-12-01-adversarial-security-review.md](2026-12-01-adversarial-security-review.md) の `H`/`M`/`L`、および D-49 で受容済みの membership 残件は既知として除外した。
- **`android/mote` は所有者が編集中のため対象外**とした（`android/app`・`android/sdk`・`android/folio` は対象）。
- 監査は読み取り専用で、追跡ファイルは変更していない。一時テストはすべて削除した。

## 2. 健全性ベースライン（`30c3266`）

| 検査 | 結果 |
|---|---|
| `cargo fmt --all -- --check` | 差分なし |
| `cargo clippy --workspace --all-targets -- -D warnings` | エラー 0 |
| `cargo nextest run --workspace --locked --no-fail-fast` | 764 passed / 1 skipped |
| `design_checks` 11 本（model/restore/admin/connect/export/membership/multi/linux/two/recovery/oauth） | すべて PASS |

`design_checks` は CI に接続されていない（所有者判断）。実行には手元での `cargo build --workspace` が必要で、無いと `FileNotFoundError: target/debug/harmiond` で失敗する。

## 3. High

### AM-1 — AU-03 の修正が wiki-gui に適用されておらず、クイックオープンのハイライトが今も panic する

- 種別: 実装欠陥（クラッシュ）・第1回記録の誤り。状態: 未修正（D-50 により wiki-desktop 専用として保留。§10）。
- 該当: [runtime.rs:36-50](../../apps/wiki-gui/src/runtime.rs#L36-L50)
- 内容: `text.to_lowercase()` のバイトオフセットを元の `text` に適用したまま。`\u{212a}`（KELVIN SIGN）+ `k`、`\u{130}`（İ）+ `i` で `&text[start..end]` が文字境界を外して panic する。
- 検証（lead、コードで確認）: `git log -- apps/wiki-gui/src/runtime.rs` は `b9031ba` と `743db40` のみで、修正コミット `5ab4956` は `apps/wiki-gui` を触っていない。第1回記録 §9 の「AU-03 を修正した」は誤り。
- 影響: クイックオープンで該当文字を含む記事を描画した瞬間に GUI が abort する。
- 推奨: 第1回の推奨どおり [wiki-core の `NormalizedMap`](../../crates/wiki-core/src/search.rs) の正規化オフセット写像を使う。最低限 `is_char_boundary` で clamp する。
- 検証: `highlighted_text("\u{212a}", "k", ...)` の回帰テスト。

### SR-1 — ポリシー遮断で in-flight ラウンドを中断すると、そのピアの自動同期が永久に止まる

- 種別: 実装欠陥（可用性）。状態: 未修正。担当が一時テストで再現済み。
- 該当: [runner.rs:112-125](../../crates/runtime/src/scheduler/runner.rs#L112-L125)、[schedule.rs:199](../../crates/runtime/src/scheduler/schedule.rs#L199)、[schedule.rs:229](../../crates/runtime/src/scheduler/schedule.rs#L229)
- 内容: 遮断時に消すのは表示用の `SchedulerState::inflight` だけで、実体の `SyncSchedule::inflight` を消さない。`complete` は `join_next` が結果を返したときだけ呼ばれるが、中断経路は結果を捨てて drain するため呼ばれない。`start_ready` の除外条件（`inflight` 含有）と `peer_seen` の早期 return により、当該ピアはランタイム寿命のあいだ復帰しない。
- 影響: 遮断時点で in-flight だったピアへのバックグラウンド同期が恒久停止。`state.inflight` は空にされるため UI には何も出ない。Android の `NodeRuntimeController.syncNow(force=true)`（ゲートを一時的に開閉する）がこの経路を日常操作から踏む。
- 検証（担当）: 2 ノード + ブラックホール endpoint で、ゲート遮断後に `sync_state().inflight` が再び非空にならないことを確認。遮断せずタイムアウトさせた対照は PASS。
- 推奨: drain 後に `schedule.abort_all()`（`inflight`/`ready` の clear）を呼ぶ。`MAX_ROUNDS - inflight.len()` は `saturating_sub` にする。

## 4. Medium

| ID | 領域 | 該当 | 内容 |
|---|---|---|---|
| NA-1 | node | [membership_state.rs:613-655](../../crates/node/src/membership_state.rs#L613-L655) | Dismiss で復活した既存 Admit が実効 member 予算と issuer 別 live 上限の計数から外れる。担当が再現（`max_effective=8` で live 11 が受理）。D-49 の 3 残件とは別の予算検査の抜け |
| NA-2 | node | [membership_state.rs:605-607](../../crates/node/src/membership_state.rs#L605-L607)、[:826-849](../../crates/node/src/membership_state.rs#L826-L849) | `apply_bounded` が候補ゼロで早期 return し、`join` で anchor != contact のとき anchor が peer 表に入らない（担当が再現）。`initialize`・既知ページ再送も同根 |
| ND-2 | node | [invocation.rs:170-186](../../crates/node/src/interpreter/invocation.rs#L170-L186) | Interpreter 呼び出しが編集トークンの固定スナップショットだけを可視性検査し、現在の可視性を再検査しない。契約 [interpreter-v1.md:219](../../contracts/interpreter-v1.md#L219) の「現在の Read 権限で可視」と不一致。kind 変更・削除後も basis 時点の本文が Provider へ渡る |
| SR-2 | runtime | [runtime.rs:436-446](../../crates/runtime/src/runtime.rs#L436-L446) | `sync_now` がホストポリシーを迂回せず、[node/design.md:170](../apps/node/design.md#L170) の「ポリシーを無視するのは手動同期だけ」と不一致。Android はゲートを開閉して回避し、それが SR-1 の引き金 |
| PD-1 | protocol | [connect.rs:12](../../crates/protocol/src/connect.rs#L12) | 統合接続要求の TTL が契約 [interpreter-v1.md:276](../../contracts/interpreter-v1.md#L276) の「5分」に対し実装は15分。未承認要求が pending 枠32を占有する |
| PD-2 | docs | [app-api.md:259](../core/app-api.md#L259)、[requirements.md:246](../core/requirements.md#L246) | `contents` 上限256は [interpreter-v1.md:109](../../contracts/interpreter-v1.md#L109) にあるが `docs/core` は「上限なし/撤廃」のまま（AU-38 の片側修正）。実装は256を強制 |
| NN-1 | net-native | [sync.rs:315-340](../../crates/net-native/src/sync.rs#L315-L340)、[:491-506](../../crates/net-native/src/sync.rs#L491-L506) | original 一覧ループにラウンド全体の期限・件数上限がない。`original_exchange` は `exchange_within` を経由せず deadline を迂回し、Active なピアが 128 件ずつ無限に返してラウンドを保持できる |
| WD-1 | worker | [challenge.rs:398](../../crates/worker/src/challenge.rs#L398) | token bucket の refill が scope 単位の `updated_at` ではなくグローバル認証時計の high-water 基準。担当が実測（同一 requester 2/s で 40/40 → 別 requester を挟むと 21/40）。全体 2/s 超で全 requester の bucket が枯れる |
| WD-2 | worker | [challenge.rs:356-377](../../crates/worker/src/challenge.rs#L356-L377) | `count_challenges(None)` が `range(prefix, 512)` の先頭512行しか数えず、requester が64を超えると store 上限256を過少計上（担当が実測、live 288 で 0）。契約 [https-peer-v2-draft.md:310](../../contracts/https-peer-v2-draft.md#L310) と不一致 |
| WD-5 | worker | [worker.js:71-100](../../deploy/cloudflare/src/worker.js#L71-L100)、[:234-252](../../deploy/cloudflare/src/worker.js#L234-L252) | 受信 body の読み取りに期限がなく、`queueDepth` を body 読み取り前から保持する。未認証の slow-body 8 本で DO の全スロットを占有し 503 busy にできる。契約 §7 の 45 秒 deadline が未実装 |
| AC-1 | cli/admin | [api.rs:539](../../apps/admin/src/api.rs#L539)、[main.rs:161-190](../../apps/cli/src/main.rs#L161-L190) | R2 端末承認プロンプトへの改行注入。管理 Web の末尾フィルタが改行を残し、CLI の `file_approval_summary` は未サニタイズ。M-15 の修正方針を取りこぼしている |
| AC-2 | cli/admin | [api.rs:574](../../apps/admin/src/api.rs#L574) | `/connect-approve` の要約が実際に適用される body の `replace` ではなく offer の `provider_replace` を表示する。同意範囲の偽装 |
| AM-2 | wiki | [import.rs:99](../../apps/wiki-server/src/import.rs#L99)、[neovide.rs:65-71](../../apps/wiki-gui/src/neovide.rs#L65-L71) | import の frontmatter `id` が無検証で `nvim --remote-send` のキー入力になる。id に `<CR>:!cmd<CR>` を仕込むと nvim がコマンド実行（到達は import 経由。node 側の hex 検証で弾かれるかは未確認） |
| AM-3 | wiki-gui | [ui.rs:14-17](../../apps/wiki-gui/src/ui.rs#L14-L17) | フォント登録が `expect` で panic（mote-hud だけ直された同型） |
| AM-4 | mote-hud | [link_preview.rs](../../apps/mote-hud/src/link_preview.rs) | `valid_image` に画素数上限なし（`photos.rs` は 48M 画素で防御）。OGP 画像でメモリ枯渇 |
| AA-2 | Android | [HarmionApplication.kt:65-67](../../android/app/src/main/java/org/harmion/android/HarmionApplication.kt#L65-L67)、[RuntimeSettings.kt:63-68](../../android/app/src/main/java/org/harmion/android/core/RuntimeSettings.kt#L63-L68) | バックグラウンド起動制限下で `startKeepAlive` が失敗すると設定が無言で OFF になる（AU-01 修正の副作用） |
| AA-3 | Android | [HarmionNodeService.kt:185](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt#L185) | AU-26 の残り。`status`/`nodeSummary`/`beginApproval`/`registerCaller` が無期限 `runBlocking`（未承認アプリからも呼べる） |
| HY-1 | CI | [ci.yml:95-100](../../.github/workflows/ci.yml#L95-L100) | Gradle キャッシュ path `target/gradle-home` が `GRADLE_USER_HOME` と一致せず常に miss。`shipping.md` の `gradle/actions/setup-gradle` 記述とも乖離 |
| HY-2 | flake | [flake.nix:406-416](../../flake.nix#L406-L416) | `.#default` の buildEnv と `harmion-update` の symlink 一覧に `notes-import` が無く、CI でもビルドされない。`shipping.md` は native レーンに含めると記載 |
| HY-3 | CI | [shipping.md:314](../ops/shipping.md#L314) | 「CI は `NODE_ID` の一致を確認する」に対応する検査が存在しない（`.github/`・`scripts/` に NODE_ID 参照 0 件） |

## 5. Low（カテゴリ別の抜粋）

- FFI・ハンドル: `CF-1`（FFI の close が live 購読を wire で unsubscribe せず捨てる）、`CF-3`（`subscription_next` の close 競合で state リーク）、`CF-2`/`CF-7`/`CF-10`（tombstone・ハンドル表の上限非対称）、`CF-4`（`crates/android` の `read()` が空文字フォールバック）、`CF-5`（`folio-ffi::layout_editor` の逆順 segment で wiki-core が panic）、`CF-6`（`apply_link_completion` の非境界スライス）、`CF-8`（`save_originals` の自己検証上限が 1 MiB を超える）、`CF-9`（`ssh_agent_signer` が 0644 で書く）。
- node・契約: `NA-4`（owner assertion の target/session 非再照合。認可抜けではなく監査表示のずれ。`owner-auth.md:219` の記述と不一致）、`ND-1`（per-App 容量化に伴う文書ドリフト）、`ND-3`（`SessionTable` の `Default` が `new` と異なる）、`PD-3`〜`PD-9`（非 canonical number の受理、JSON 重複キー、32bit 切り詰め、未知フィールド検査の非対称、loopback origin の許容範囲、空 edit_token の往復）。
- runtime・store: `SR-3`（JoinError 腕の過剰クリア）、`SR-4`（`original_incoming` の行単位 GC と `original_next_part = COUNT(*)` の相互作用）、`SR-5`（`storage::oauth_tls` の非 hex スライス）、`SR-6`（`sync_blocked` と `sync_gate` の併用）。
- worker: `WD-3`（`reset_generation` が rate 行を消さない）、`WD-4`（未設定 Worker の `/` と `/state` が 503 でない）、`WD-6`（outbound の canonical origin 検証なし）。
- net-native: `NN-2`（Host ヘッダ重複の非検査）、`NN-3`（WebSocket の 2 MiB 判定位置）、`NN-4`（Provider detach 漏れ）、`NN-5`（ストリーミング staging の全体バイト予算なし）、`NN-6`（`complete` の所有 Provider 非検査）。
- cli/admin/mote: `AC-3`（`owner-rotate-recovery` が CLI/UI にない）、`AC-4`（管理 UI の TLS が 365 日で更新不可）、`AC-5`（mote CLI の token 検査 TOCTOU）、`AC-6`（`Credentials::refresh` が rotate 済み token を使い得る）、`AC-7`（`/node` 要約の endpoint 欠落）。
- mote-hud/wiki: `AM-5`〜`AM-12`（OGP の SSRF、`wl-copy` の期限なし待ち、見出し解析の不一致、wiki-lsp のフェンス診断・応答長、wiki-core オフセット API の非境界 panic、backlinks の未エスケープ、HUD IPC の部分コマンド実行）。
- Android: `AA-1`（回帰。`STRAY_START_NOTIFICATION_ID` と `CONFLICT_ID` がどちらも `0x4842`）、`AA-4`（QR の上限なし）、`AA-5`（1 MiB 上限の事前表示なし）、`AA-6`（SDK の `CancellationException` 握り）、`AA-7`（`Session.authorize` が sessionMutex を最大12分保持）、`AA-8`（ApprovalActivity の回転）。
- 衛生: `HY-4`（`CACHIX_AUTH_TOKEN` を PR job にも展開）、`HY-5`（backup unit が flake/`harmion-update` に入らない）、`HY-6`（`licenses.md` の MPL 記述と `about.toml` の uniffi が矛盾）、`HY-7`（`admin-worker.md` の行参照のずれ）、`HY-8`（`shipping.md` §5 の CI 記述ドリフト）。

## 6. 第1回の修正確認（回帰・抜け）

- **回帰（修正が壊れている）**: `AM-1`（AU-03 の wiki-gui 修正が存在しない）、`AA-1`（`5ab4956` の新定数が既存通知 ID と衝突）。
- **部分修正**: `NA-1`/`NA-2`（AU-04 の予算検査に別の抜け）、`ND-2`（Interpreter の可視性）、`SR-2`（`sync_now` とポリシー）、`AU-09`（`check_common` を `open()` 前に移動したが署名検証前の `open()` は残る）、`AU-26`（`AA-3`）、`AA-4`/`AA-5`。
- **修正確認（回帰なし）**: `AU-05`（mote-hud の通知）、`AU-10`（dispatch 前後の `storage.sync()`）、`AU-11`（globalThis 参照なし）、`AU-12`〜`AU-18` の CI/flake 系のうち実行されたもの、`AU-20`（CLI の承認要約）、`AU-27`（app/folio）、`AU-28`、`AU-29`（per-App 分離）、`AU-30`（BFS 化）、`AU-31`、`AU-32`、`AU-33`（`connection_capacity`）、`AU-34`（Provider WS の Origin 検査）、`AU-35`（64 KiB/128 KiB の切り分け）、`AU-36`（TTL/GC）、`AU-37`（未設定 Worker の 503）、`M-05`〜`M-08`、`L-20`、`L-22`。
- **第1回記録の訂正**: AU-19 の「extern "C" 越しなので abort する」は uniffi 0.33 では成立しない。同期エクスポートは `catch_unwind` され Kotlin の `InternalException` になる（JNI の `extern "system"` は abort のまま）。
- **保留のまま（悪化なし）**: `AU-08`、`AU-16`、`AU-21`、`AU-22`、`AU-24`、`AU-25`、wiki 系の UI コピー。`D-49` の membership 残件。

## 7. 良好だった点（確認結果）

- 認可: R2 の全操作が `owner::authorize` を通り、`owner::challenge` は操作と `args_hash` を束縛する。`connect::start` は上限時に未承認の最古の要求を追い出し、secret は定数時間照合、`complete` は PKCE を照合する。
- 署名 HTTPS: `issue_challenge` は challenge 行の CAS で消費し、レスポンスを要求ハッシュに束縛する。`provision` は root が自己発行 Admit であることと member の鍵・binding を検査し、再適用で pin を増やさない。codec は単一バイト変異 3,386 件すべて再符号化一致。
- Worker: ルーティングは fail-closed（未知 path 404、非 GET/POST 405、`/peer/v2/*` の query/Origin 付き 400）。`admin_handle` は bearer 検査を `open()` より前に置き、`provision` は bootstrap token を body 読み取り前に検査する。outbound は `redirect: "manual"`・15 秒の `AbortSignal`・応答長の二重検査・subrequest 予算の共有を行う。
- SQLite: 全クエリがプレースホルダ。トランザクションは drop で rollback。schema 0..=25 の版管理は妥当で、部分初期化 DB を検出して idempotent initializer を再実行する。
- Android: WebView 皆無、`allowBackup=false`、PendingIntent は `FLAG_IMMUTABLE`、TokenStore は Keystore AES-GCM、`NodeClient` は bind 前にノード APK 署名を照合する。
- 衛生: 全 `uses:` が 40 桁 SHA pin、`persist-credentials: false`、`pull_request_target`/`write-all` なし、`check-doc-links.pl` は broken 0、追跡ファイルに秘密情報なし。

## 8. 未検証

- Android の実行時挙動（`AA-2`、`AA-3`、`AA-8`）は静的読解で、実機・エミュレータ未確認。`android/mote` は編集中のため対象外。
- `SR-1` 以外の実行検証は限定的。`WD-1`/`WD-2` は担当が一時テストで実測、`NA-1`/`NA-2` は担当が再現した。
- `WD-5` は Cloudflare 側の body 受信期限を未確認。`AU-10` の `storage.sync()` が実環境で物理 flush するかは未確認（第1回から継続）。
- `AM-2` は node 側の hex 検証で弾かれるか未確認。`SR-4` は静的読解のみ。
- Android の `folio` UI 層（約 6,000 行）と `sdk` の一部、`android/app` の一部画面は精読していない。

## 9. 対応方針

- 記録時点では未修正。`SR-1` は影響が明確なので優先度が高い。`AM-1` は wiki-gui 専用のため D-50 で保留（§10）。`AA-1` は通知 ID の変更のみ。
- `PD-2`・`HY-2`・`HY-3`・`HY-6`・`HY-8`・`ND-1`・`AC-3` は文書と実装のどちらを正とするかの判断が要る。`PD-2` の 256 は敵対的レビュー H-05 の緩和なので、`docs/core` を正すのが妥当。
- 判断は設計文書へ移し、この記録には経緯だけを残す。

## 10. 保留（wiki-desktop 専用）

所有者の判断（D-50）により、`apps/wiki-gui`・`apps/wiki-server`・`apps/wiki-lsp` だけに依存する指摘は、Folio Android の安定化を優先するあいだ保留する。Folio Desktop を同時に安定化させる余力がないためである。`crates/wiki-core` と `crates/folio-ffi` は Folio Android も使うので保留しない。

保留する指摘:

- 第2回: `AM-1`（wiki-gui のハイライト panic）、`AM-2`（wiki-server の import → wiki-gui の nvim 入力）、`AM-3`（wiki-gui のフォント登録 panic）、`AM-7`（wiki-gui の見出し解析）、`AM-8`・`AM-9`（wiki-lsp）、`AM-11`（wiki-server の backlinks）。
- 第1回: `AU-08`（wiki-gui の read timeout）、`AU-16`（wiki-gui/wiki-server/wiki-lsp の derivation 不在）、`AU-21`（wiki-server の行長）、`AU-22`（wiki-lsp の framing）、`AU-24`（wiki-server/wiki-gui の socket）、`AU-25`（wiki-gui の nvim ブロック）、wiki 系の UI コピー。

保留しないもの: `AM-4`〜`AM-6`・`AM-10`・`AM-12` のうち mote-hud と `crates/wiki-core` の分（Folio Android が `folio-ffi` 経由で使う）、および node・runtime・net-native・worker・Android・CI の全項目。

## 11. 修正（2026-12-21）

所有者の指示で、D-50 の保留分（§10）を除く指摘を優先順に1件ずつ修正した。修正ごとにコミットし、都度 `cargo nextest` などで確認した。以下はコミット単位の対応。

| 指摘 | コミット | 内容 |
|---|---|---|
| SR-1 | `e1b6b2c` | 遮断中断時に `SyncSchedule::abort_all` で in-flight を解放。`MAX_ROUNDS` の減算を `saturating_sub` に。単体テスト追加 |
| NA-1, NA-2 | `d48d6c0` | 実効 member 予算を `prospect_live` 全体で検査。候補ゼロでも `project()` を実行。回帰テスト2件 |
| AA-1, AA-2, AA-3 | `5b39e8d` | stray 通知 ID を `0x4844` に。起動拒否で設定を消さず前面復帰で再試行。binder 呼び出しを Semaphore + `withTimeoutOrNull` で制限 |
| ND-2 | `088b9c3` | Interpreter 呼び出しが現在スナップショットの可視性も検査。回帰テスト追加 |
| NN-1 | `9aa2754` | original 一覧ループに 256 件 / 60 秒の上限 |
| SR-2 | `5c4e277` | 手動同期はホストポリシーを迂回。回帰テスト追加 |
| WD-1, WD-2, WD-3, WD-5 | `1a0277b` | rate bucket を自身の `updated_at` 基準に、challenge 計数をページング、`reset_generation` で rate 行も削除、body 読取に 45 秒期限。回帰テスト追加 |
| AC-1, AC-2 | `03be277` | 端末承認の各値を `one_line` でサニタイズ、`connect-approve` は適用される `replace` を表示。回帰テスト2件 |
| PD-1, PD-2 | `c0f40db` | 契約の接続 TTL を実装に合わせ15分へ、`docs/core` の Content 上限を256へ |
| HY-1, HY-2, HY-3 | `536c974` | `GRADLE_USER_HOME` を CI に設定、`.#default` と `harmion-update` に `notes-import` を追加、`NODE_ID` 記述を実態に |
| WD-4, WD-6 | `bea365a` | 未設定 Worker は `/`・`/state` も 503、outbound の origin を canonical 検証 |
| SR-5, SR-6 | `8e5a117` | `oauth_tls` のラベルを hex 安全に、`sync_blocked` と `sync_gate` の併用を拒否 |
| ND-3 | `9dd40a1` | `SessionTable::default` を `new` と一致 |
| ND-1, NA-4 | `b095cb6` | per-App 容量と owner assertion の target を文書化 |
| NN-2〜NN-6 | `8e92474` | Host 重複の拒否、WS の parse-before-bound、Provider の全終了経路で detach、所有 Provider のみ完了、ストリーミングの全体バイト予算 |
| HY-4〜HY-8 | `093d900` | Cachix token を main のみ、backup unit を同梱、licenses/cache/`admin-worker`/`shipping` の記述を修正 |
| AA-4, AA-6, AA-7, AA-8 | `8e84795` | QR の長さ上限、SDK の cancellation 伝播、`authorize` のロック範囲縮小、回転耐性 |
| CF-5, CF-6 | `4c01746` | wiki-core の editor / completion を文字境界へ clamp |
| SR-6 | `3bd4665` | Android のエラー対応表に `invalid_sync_options` を追加 |
| CF-4 | `e98641b` | JNI の文字列読み取りを失敗可能に |
| PD-7 | `e15f1fb` | `InvokeParams`/`ProviderContent` に `deny_unknown_fields` |
| AM-4, AM-5 | `0936660` | OGP 画像に画素上限、loopback/private を preview 対象外に |
| AM-10 | `86692d0` | outline のオフセットを文字境界へ clamp |

### 判断が要ったもの

- PD-1: 実装が初期から15分だったため、契約を15分に合わせた（承認ウィンドウを狭めない）。
- PD-2: 256 は敵対的レビュー H-05 の増幅緩和なので、`docs/core` を256に合わせた。
- HY-2: `shipping.md` が native レーンに含めるとしているので、`notes-import` を `.#default` と `harmion-update` に追加した。
- HY-3: 期待 `NODE_ID` を保存する仕組みが無いため、文書を「deploy 後の `/ready` で identity 不一致を 503 として検出する」に直した。

### Low の追加修正（3回目、`6a93ba9`〜`d2b2984`）

- CF-1・CF-3: FFI が blocking 呼び出しの間ずっと `Arc<ClientHandle>` を保持するようにし、`close` と競合しても wire 購読を落とさずに unsubscribe する。
- CF-2: `cache_close` の tombstone 集合に上限を設けた。
- CF-7・CF-10: link-graph と running-node のハンドル表に上限を設けた。
- CF-8: `original-commit` の本文上限を FFI が受理する範囲に合わせた。
- CF-9: `ssh_agent_signer` のディレクトリを 0700、公開ファイルを 0600 にした。
- AM-6: `wl-copy` の待機を2秒で打ち切るようにした。

### Low の追加修正（4回目、`001a734`〜`982faf6`）

- AC-3: `harmion owner-rotate-recovery` を追加（R2、旧コードを失効させ新コードを表示）。
- AC-4: root を10年にし、root 鍵を保存して leaf を30日前に自動再署名する。`harmiond` の OAuth TLS も同じ。
- AC-5: mote の token file を `O_NOFOLLOW` で開き、同じ fd を検査して読む。
- AC-6: 別プロセスが rotate 済みなら、期限切れでも保存済み credential を採用してから refresh する。
- AC-7: 端末承認の要約に Cluster ID・通信方式・署名鍵の fingerprint を出す。
- AA-5: Folio のエディタが 1 MiB 上限を入力中に示し、超過時は送信しない。
- AM-12: 改行で終わらない部分コマンドを実行しない。
- PD-3〜PD-5・PD-9: query/search の非 canonical number を拒否、JSON の重複キーを拒否、ストリーム上限の 32bit 切り詰めを修正、空 edit_token を往復させる。
- 追加テスト: 上記に加え CF-5・AM-10 の不正オフセット、AM-12 の部分コマンド、AC-5 の symlink、AC-7 の要約、AC-4 の leaf 更新、PD-3/PD-4/PD-9。

### 検証

- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo nextest run --workspace --locked --no-fail-fast`（**775 passed / 1 skipped**。修正前は 764 passed。回帰テスト11件を追加）。
- Android: `:app:compileDebugKotlin`・`:sdk:compileDebugKotlin`（修正のたびに確認）。
- `nix build .#default --no-link`（`notes-import` 同梱後）、`nix eval .#default.name`。
- `perl scripts/check-doc-links.pl`（broken 0）、`node --check deploy/cloudflare/src/worker.js`、`bash -n scripts/harmion-update`。

### 残り（未修正）

- なし（SR-3・SR-4 はレビュー後の追加修正で解消。下記）。
- なし（CF-1〜CF-3・CF-7〜CF-10 は追加修正で解消。下記）。
- なし（AC-3〜AC-7 は追加修正で解消。下記）。
- なし（AA-5 は追加修正で解消）。
- なし（AM-6・AM-12 は追加修正で解消）。AM-7〜AM-9・AM-11 は D-50 で保留。
- なし（PD-3〜PD-9 は追加修正で解消）。
- これらはいずれも Low で、悪用経路が未確認または到達不能なものが中心。必要になった時点で個別に直す。

### 修正のレビューと追加修正（2026-12-21）

一連の修正コミットを敵対的にレビューした（`target/audit/fix-review.md`）。19件は正しいと確認し、1件の回帰と5件の不十分を直した。

- **RV-1（High・回帰）**: NN-1 の上限が「列挙した item」を数えていたため、original は hash 順の先頭256件しか同期されず、257件目以降が恒常的に到達不能だった。上限を **新規ダウンロード数** に変え、列挙は時間（60秒）だけで縛るようにした。回帰テスト `a_large_original_inventory_syncs_across_rounds`（300件を複数ラウンドで同期）を追加（`7c79d39`）。
- **RV-3**: NA-1 で「Dismiss は予算満杯でも拒否されない」というコメントが偽になったため訂正（`bcb1a79`）。
- **RV-7**: AM-5 が IPv6 ULA・link-local と IPv4-mapped loopback を素通りしていたため拒否を追加（`0aba3a3`）。
- **RV-9・RV-11**: 常時稼働の実行状態を設定画面に出す。回転で承認トークンが消費されない経路を塞ぐ（`3923770`）。
- **RV-4・RV-5・RV-6**: `architecture.md`・`interpreter-memo.md` の件数上限、`harmion-update --systemd` の backup unit、`admin-worker.md` の行参照を直した（`038d2e2`）。

レビュー後の追加修正（2回目、`224b225`・`0ff6dc4`・`7cf989c`・`c0d5663`）:

- RV-2: 拒否した要求がトークンを消費して負債を深めていたのをやめた（拒否時は現在の残量を保存）。
- PD-6: Provider の `status:"error"` でも未知フィールドを拒否。PD-8: web_origin を `127.0.0.1` と `::1` に限定。
- SR-3: ラウンド内の panic を `catch_unwind` で `(node, Err)` に変換し、そのピアの枠だけを解放する。
- SR-4: ステージング GC を `(sender, hash)` 単位にし、途中の part だけを消して再開を楔状に止めるのをやめた。回帰テスト追加。

残るレビュー指摘（いずれも Low）:

- RV-8（残り）: SR-1 の配線（`runner.rs` の遮断経路）は統合テストで守れていない。遮断時に round が in flight である必要があり、テスト用の遅い transport が無いと決定的に再現できないため、flaky なテストを足さずに残した。CF-4（JNI）と AM-4（巨大画像の画素上限）もテスト未追加。
- RV-10: NA-2 の空ページ投影が `IdentityMismatch` を返し得る（peer 表の不変条件上は到達しない）。
- RV-12: AA-7 で `authorize` が非排他になり、同時に呼ぶと pending approval の保存が交錯し得る（アプリは通常1回しか呼ばない）。

## 12. 残存リスクの見積り（2026-12-21）

修正と検証のあとに、クリティカルな欠陥が残っている確率を主観的に見積もった。測定値ではなく判断である。

**検証済み**

- 単体・結合テスト 789件（失敗0、skip は既存の Neovide 1件のみ）、`clippy -D warnings`、`fmt`。
- design_checks 11本を実 daemon で通過: 多プロセス同期（chain/ring 転送、分断、遅延競合、クラッシュ再起動、echo 停止、定期同期）、membership 同期、復旧、OAuth（TLS 信頼・PKCE・scope・replay・失効）、管理、restore、export、linux service、connect。
- Android の app/sdk/folio/mote コンパイル、`nix build .#default`。

**未検証（リスクの所在）**

1. D-50 で保留した wiki-desktop 専用の指摘（AM-1〜AM-3・AM-7〜AM-9・AM-11、AU-08 ほか）。既知の未修正で、影響は wiki-gui/wiki-server/wiki-lsp に限られる。
2. 今回追加したコードのうちテストが無い経路: SR-1 の runner 配線（RV-8）、CF-4（JNI）、AM-4（画像の画素上限）、AC-4 の admin 側 `identity()` 更新分岐（runtime 側は単体テスト済み）、AA-5（Folio エディタの実挙動）。
3. Android の実機・エミュレータ動作。binder、ライフサイクル、Compose、通知はコンパイル確認のみ。
4. 監査自体の未読範囲: mote-hud の actions/list/menu/chrome/rows/state/layout と wiki-gui の一部は grep 走査のみ。
5. 今回の差分は 114 ファイル・約 3,200 行。敵対的レビューで High の回帰が1件見つかった実績があり、新規コードの欠陥率はゼロとは言えない。

**見積り**

- 触って E2E で覆えている主要経路（同期・membership・保存/読み出し・承認）のクリティカル欠陥: **およそ 2〜5%**。
- リポジトリ全体（保留中の wiki-desktop と未検証の Android/mote-hud UI を含む）: **およそ 10〜20%**。

確率を最も下げる作業は、実機での Android スモーク（Folio の保存/読み出し、Mote の行列送信、承認フロー）、SR-1 配線と CF-4・AM-4 のテスト、そして今回の差分全体に対する2回目の敵対的レビューである。

## 13. CI 回帰の修正（2026-12-21）

このバッチを push したあと main の CI が赤になった。原因はいずれも同じバッチの副作用で、4件を直した。

- **worker build（wasm32 のコンパイル失敗）**: `1a0277b` が `DoKvTransaction` の `range` を `range_from` に改名したため、trait の `range` が未実装になった（E0046）。`do_bridge` は `#[cfg(target_arch = "wasm32")]` なのでホストの clippy・nextest では検出できず、`deploy/cloudflare/build.sh` だけが落ちていた。`range` を実装し直した。
- **folio のリンク系テスト15件**: `d6e389c`（CF-7）がハンドル表を8個で打ち切り、超過時に `-1` を返していた。Kotlin 側は `finalize()` が走るまでハンドルを解放しないため、9個目以降の `LinkIndex` はすべて空の結果を返す。肯定的な assert を持つテストだけが落ち、`assertNull` のように空でも通るテストは素通りしていた。上限はそのままに、**最後に使われた時刻が最も古い**グラフを退避する方式へ変え、回帰テスト `link_graph_registry_evicts_instead_of_refusing` を追加した。
- **android lint**: `5ab4956` の `SaveRules` が `LinkedHashSet#addLast`（API 35）を使っており、minSdk 29 で NewApi エラーになった。`LinkedHashSet#add` も末尾に追加するため置き換えた。
- **third-party-notices**: Cargo.lock の更新で X.509 パース系（`x509-parser`・`asn1-rs`・`der-parser`・`nom` ほか）の依存が増え、notices が stale になっていた。再生成した。

検証: `cargo build -p harmion-worker --target wasm32-unknown-unknown --release`、`cargo nextest run -p harmion-folio-ffi`（15 passed）、`:folio:testDebugUnitTest`（314 passed）、`:app:lintDebug :sdk:lintDebug :mote:lintDebug :folio:lintDebug`、`generate-third-party-notices.sh --check`、`npm audit --audit-level=moderate`（0 vulnerabilities）。
