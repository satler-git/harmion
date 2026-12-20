# コード監査と健全性チェック（2026-12-20）

状態: 記録
対象: リポジトリ全体（`crates/`、`apps/`、`android/`、`contracts/`、`deploy/`、`scripts/`、`docs/`、`.github/workflows/`）
最終更新: 2026-12-20
正となる実装: 監査時点の作業ツリー（`c9fdc96`、作業ツリーはクリーン）。指摘箇所は本文の各節に示す。

## 1. 方法と範囲

- 8領域（domain/protocol/client/runtime/local/mote-core/wiki-core、node/store-sqlite、net-native/worker/android crate/contracts、Android node/sdk、Android mote/folio、daemon/cli/admin/notes-import/FFI、mote-hud/wiki-gui/wiki-server/wiki-lsp、リポジトリ衛生）に分けて並行に読み、High は原典で再確認した。
- 静的読解が主。加えて `cargo fmt` / `clippy` / `test` / `audit` / `build` と `design_checks/*.py` を実測した。
- [implementation-review.md](implementation-review.md) の `R01`〜`R79` と [2026-12-01-adversarial-security-review.md](2026-12-01-adversarial-security-review.md) の `H`/`M`/`L` は既知として除外した。**回帰は検出しなかった。**
- 監査は読み取り専用で、リポジトリのファイルは変更していない。指摘 ID は `AU-` とし、既存の `R`/`H`/`M`/`L`/`W`/`A`/`F` と衝突させない。

## 2. 健全性ベースライン（2026-12-20、`c9fdc96`）

| 検査 | 結果 |
|---|---|
| `cargo fmt --all -- --check` | 差分なし |
| `cargo clippy --workspace --all-targets` | エラー 0。警告 35 はすべて `rustls::crypto::ring::default_provider` の非推奨（19 箇所） |
| `cargo test --workspace --locked` | 96 バイナリ / 720 passed / 0 failed |
| `cargo audit` | 脆弱性 0。unmaintained 3（basic-toml 0.1.10、chrono 0.4.46、paste 1.0.15） |
| `cargo build --workspace --locked` | 成功 |
| `design_checks/model_check.py` | PASS（10 シナリオ 492 順列とプロトコル障害検査） |
| `design_checks/restore_process.py` | PASS |
| `design_checks/admin_process.py` | PASS |
| `design_checks/connect_process.py` | PASS |
| `design_checks/export_process.py` | PASS |
| `design_checks/membership_process_sync.py` | PASS（3 節すべて） |
| `design_checks/multi_process_sync.py` | PASS（5 daemon） |
| `design_checks/linux_service.py` | PASS（2 節） |
| `design_checks/two_process_sync.py` | **FAIL**（AU-06） |
| `design_checks/recovery_process.py` | **FAIL**（AU-06） |
| `unsafe_code = "forbid"` | 24 メンバー中 22 が `[lints] workspace = true` を継承。`crates/android` と `crates/client-ffi` のみ JNI 境界として理由コメント付きで `allow`。実 `unsafe {}` ブロックはリポジトリに存在しない |

## 3. High

### AU-01 — Android の常時稼働サービスが Android 15 以降で必ずクラッシュする

- 種別: 実装欠陥（OS 制約への未対応）。状態: 未修正。
- 該当: [KeepAliveService.kt:44](../../android/app/src/main/java/org/harmion/android/service/KeepAliveService.kt#L44-L53)、[KeepAliveService.kt:63](../../android/app/src/main/java/org/harmion/android/service/KeepAliveService.kt#L63)、[AndroidManifest.xml:86-90](../../android/app/src/main/AndroidManifest.xml#L86-L90)、[build.gradle.kts:55](../../android/app/build.gradle.kts#L55)
- 内容: `FOREGROUND_SERVICE_TYPE_DATA_SYNC` で常駐し、`targetSdk = 36`。Android 15 以降、dataSync 型のフォアグラウンドサービスは 24 時間あたり累計 6 時間でシステムから `Service.onTimeout(int, int)` を呼ばれ、数秒以内に `stopSelf()` しないと `RemoteServiceException` でプロセスが終了する。このサービスは `onTimeout` を実装せず `START_STICKY` で再開するため、常時稼働を有効にした利用者は必ず上限に達する。
- 影響: ノード停止、DB ロックの非クリーン解放、通知消失。無期限常駐という設計前提が targetSdk 36 では成立しない。
- 推奨: `onTimeout` で `stopSelf()` し状態を UI に反映する。`RuntimeSettings.startKeepAlive`（[RuntimeSettings.kt:47-52](../../android/app/src/main/java/org/harmion/android/core/RuntimeSettings.kt#L47-L52)）の `startForegroundService` を `try/catch` し、失敗時は設定を戻す。常時稼働を WorkManager へ寄せる判断も要る。
- 検証: `adb shell device_config put activity_manager data_sync_fgs_timeout_duration 60000` を設定し、常時稼働 ON・バックグラウンド待機で logcat を確認する（未実施）。

### AU-02 — 任意アプリが Harmion ノードのプロセスを落とせる

- 種別: セキュリティ（可用性）。状態: 未修正。
- 該当: [AndroidManifest.xml:78-82](../../android/app/src/main/AndroidManifest.xml#L78-L82)、[HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt)
- 内容: `HarmionNodeService` は `exported="true"`・権限なし・`foregroundServiceType="dataSync"` だが、`onStartCommand` も `startForeground` も持たない。端末上の任意アプリが明示 Component で `startForegroundService()` を呼ぶと、5 秒以内の `startForeground()` 義務を果たせずプロセスがクラッシュする。
- 影響: 未承認アプリが繰り返しノードを停止できる（DoS）。
- 推奨: バインド専用サービスから `foregroundServiceType` を外し、`onStartCommand` で未知の起動要求を `stopSelf(startId)` にする。可能なら `exported` を外すか署名権限で保護する（SDK は明示 Component で bind するため bind は維持できる）。
- 検証: 別アプリから `startForegroundService` を実行し、logcat の `RemoteServiceException` を確認する（未実施）。

### AU-03 — wiki-gui の検索ハイライトが非境界バイトでスライスし panic する

- 種別: 実装欠陥（クラッシュ）。状態: 未修正。
- 該当: [runtime.rs:36-50](../../apps/wiki-gui/src/runtime.rs#L36-L50)
- 内容: `text.to_lowercase()` のバイトオフセットを元の `text` に適用している。`to_lowercase()` は文字によって UTF-8 長が変わるため `&text[start..end]` が文字境界を外す。
- 検証（実施済み）: 同等コードを実行し再現した。`text="\u{212a}"`・`needle="k"` で `end=1` となり `end byte index 1 is not a char boundary; it is inside 'K' (bytes 0..3 of string)` で panic する。`ẞ`（U+1E9E → `ß`）と `İ` でも同様。
- 影響: クイックオープンで該当文字を含む記事を描画した瞬間に GUI が abort する。
- 推奨: [wiki-core の `NormalizedMap`](../../crates/wiki-core/src/search.rs) が正規化オフセットを元テキストの文字境界へ写像しているので、その実装を再利用する。最低限 `is_char_boundary` で clamp し、`text.len()` と `lower.len()` を混ぜない。
- 検証: `highlighted_text("\u{212a}", "k", ...)` の回帰テストを追加する。

### AU-04 — ピン済みピアが membership ログを埋めると、以後の参加・退役が恒久的に不可能になる

- 種別: 実装欠陥（恒久的な機能喪失）。状態: 未修正。
- 該当: [membership_state.rs:427-446](../../crates/node/src/membership_state.rs#L427-L446)、[membership.rs:173-178](../../crates/node/src/membership.rs#L173-L178)、[membership.rs:201-214](../../crates/node/src/membership.rs#L201-L214)、[adapter.rs:235-258](../../crates/store-sqlite/src/adapter.rs#L235-L258)
- 内容: `apply` は署名と cluster だけ検証した証明書を、有効（rooted）か否かを問わず追記する。唯一の歯止めが `known.len() >= MAX_MEMBERSHIP_CERTIFICATES`（16,384）の `InvalidRequest` で、membership ログを削除する SQL はリポジトリに存在しない。`authenticate_signed_https` と `authenticate_peer` は membership コマンドを「永続的にピンされた identity」なら退役済み・競合中でも許可する。
- 影響: 退役させたはずのピアが nonce を変えた自己署名証明書を 16,384 件（1 ページ 128 件で 128 ページ）送るだけでログが満杯になり、以後の Admit はすべてロールバックする。新規ノードの参加も侵害ノードの退役も記録できなくなる。回復は手作業の DB 操作か新 Node ID での restore（R23）のみ。
- 推奨: 上限を「有効な証明書」だけ数える、issuer 単位のクォータ、非有効・古い証明書の回収とその手順の文書化のいずれか。
- 検証: store-sqlite のテストで自己署名証明書を上限まで投入し、以降の `apply` が `InvalidRequest` になることを確認する（未実施）。

### AU-05 — mote-hud が誤ったサードパーティ通知を同梱している

- 種別: 出荷物の欠陥（ライセンス順守）。状態: 未修正。
- 該当: [flake.nix:341](../../flake.nix#L341)、[generate-third-party-notices.sh:80-84](../../scripts/generate-third-party-notices.sh#L80-L84)、[licenses.md:16](../ops/licenses.md#L16)
- 内容: `flake.nix` は `mote-hud` の通知として Mote CLI 用の `licenses/mote/THIRD-PARTY-NOTICES.txt` を配置する。通知生成は 5 配布物のみで `licenses/mote-hud/` は存在しない。
- 検証（実施済み）: `mote-hud` が依存する anti-webui / wgpu / naga の記載は `licenses/mote/` に 0 件。同じ anti-webui を使う `licenses/wiki-gui/` は 13 件。`mote-hud` は `.#default` に含まれ `harmion-update` で配布される。
- 影響: 帰属表示とライセンス全文が欠落したバイナリが出荷されている。`licenses.md` の記載とも一致しない。
- 推奨: `generate_artifact mote-hud apps/mote-hud/Cargo.toml` を追加し、`flake.nix` の install 行を差し替える。`licenses.md` の表も実装に合わせる。
- 検証: `grep -c anti-webui licenses/*/THIRD-PARTY-NOTICES.txt` と生成対象の照合。

### AU-06 — 文書が検証根拠として引用する統合チェックが 2 件失敗する

- 種別: 検証基盤の回帰。状態: 未修正（原因特定済み）。
- 該当: [two_process_sync.py:192](../../design_checks/two_process_sync.py#L192)、[recovery_process.py:62](../../design_checks/recovery_process.py#L62)、[schedule.rs:47-60](../../crates/runtime/src/scheduler/schedule.rs#L47-L60)、[runner.rs:49-78](../../crates/runtime/src/scheduler/runner.rs#L49-L78)
- 内容: `two_process_sync.py` は起動同期の待機で 404、`recovery_process.py` は「startup failed sync was not observed」で失敗する。両者は同一の根因で、該当箇所の `start(120)` を `start(5)` に変えると **どちらも PASS する**ことを実験で確認した。原因は起動時に `seed` が「前回の成功時刻 + `sync_seconds`」を due として復元し、再起動が間隔内なら起動ラウンドがピアに一切接触しないこと。DB 実測でも、A の成功観測が `1797752320658698µs` のとき 120 秒間隔では次の due は約 119 秒後だった。
- 導入: commit `dcec6c5`（2026-12-12「stop retrying offline peers on every background sync」）が `crates/runtime/src/scheduler.rs` に due ゲートを追加した際、`design_checks/` は更新されなかった。[implementation-review.md:496](implementation-review.md#L496) と [:590](implementation-review.md#L590) の検証記録は 2026-11-22 のもので当時は正しい。
- 影響: 文書が「成功した」と記録する検証が現在は再現しない。CI が `design_checks` を実行しないため誰も検出しない。
- 判断が必要: ハーネスの期待が古いのか、起動時に未送信のあるピアを due 扱いにするのか。後者なら未同期のローカル変更が再起動後、既定 30 分・失敗後は最大 1 時間送られない現状も併せて直す。
- 検証: 上記 2 スクリプトの再実行。

## 4. Medium

| ID | 種別 | 該当 | 内容 |
|---|---|---|---|
| AU-07 | 実装欠陥 | [schedule.rs:47-60](../../crates/runtime/src/scheduler/schedule.rs#L47-L60) | 再起動が間隔内だと、未同期のローカル変更があっても起動ラウンドが走らない（AU-06 の製品側） |
| AU-08 | 回帰 | [runtime.rs:93](../../apps/wiki-gui/src/runtime.rs#L93)、[:188](../../apps/wiki-gui/src/runtime.rs#L188) | `rpc` の read timeout が 5 秒固定なのに `watch` は 20 秒 long-poll を要求。必ず 5 秒で切れ、全件 `list` と全記事再描画が 5 秒周期で走る（[status.md:81](../apps/folio/status.md#L81) の設計に反する） |
| AU-09 | セキュリティ（容量） | [do_bridge.rs:312-321](../../crates/worker/src/do_bridge.rs#L312-L321) | frame decode は構造検証のみで、cluster/pin/署名の検証前に `open()`（BEGIN IMMEDIATE + DDL 15 文）を実行。`/peer/*` は Access bypass で公開到達可能 |
| AU-10 | 契約違反 | [entry.rs:89-95](../../crates/worker/src/entry.rs#L89-L95)、[worker.js:287-302](../../deploy/cloudflare/src/worker.js#L287-L302) | 契約が要求する「consume commit 後の耐久 flush」が無く、handler 後に 1 回だけ `storage.sync()`。replay 窓が残る |
| AU-11 | 実装欠陥 | [worker.js:253-269](../../deploy/cloudflare/src/worker.js#L253-L269) | `globalThis.__harmionDo` を await をまたいで設定/復元するため、同一 isolate の別 DO と競合し SQL の宛先が入れ替わり得る |
| AU-12 | CI の穴 | [ci.yml:48](../../.github/workflows/ci.yml#L48)、[shipping.md:165](../ops/shipping.md#L165) | clippy に `-D warnings` が無く、文書が定める lint ゲートが機能していない |
| AU-13 | CI の穴 | `.github/workflows/` | `nix flake check`、secret scan、workflow lint、`design_checks` がいずれも無い（0 件） |
| AU-14 | CI の穴 | [nightly-android.yml](../../.github/workflows/nightly-android.yml) | 文書が定める emulator E2E・実プロセス同期・Worker probe・依存監査を実装していない |
| AU-15 | CI の穴 | [ci.yml:98-123](../../.github/workflows/ci.yml#L98-L123)、[sdk/build.gradle.kts:47-55](../../android/sdk/build.gradle.kts#L47-L55) | `assembleRelease` を一度もビルドしないため、release の証明書ピン強制が回帰検出されない |
| AU-16 | 文書と実装の乖離 | [flake.nix](../../flake.nix)、[AGENTS.md](../../AGENTS.md) | AGENTS.md は「`wiki-gui` のフォントは Nix package で必ず設定せよ」と定めるが、`wiki-gui`/`wiki-server`/`wiki-lsp` の derivation が存在しない |
| AU-17 | 文書の自己矛盾 | [shipping.md:188](../ops/shipping.md#L188) | native を GitHub Release + attestation で出すと読めるが、AGENTS.md は「flake のみ」と定める。attestation は workflow に 0 件 |
| AU-18 | CI の穴 | [check-doc-links.pl:24](../../scripts/check-doc-links.pl#L24) | CI 未接続で、`#L` アンカーも検証しない。実際に [roadmap.md:70](../roadmap.md#L70) などの行参照は既にずれている |
| AU-19 | 実装欠陥（FFI） | [convert.rs:30-35](../../crates/folio-ffi/src/convert.rs#L30-L35)、[outline_edit.rs:86-91](../../crates/wiki-core/src/outline_edit.rs#L86-L91) | UTF-16 位置を「その位置以下の先頭バイト」に写像するだけで行末を保証せず、`&text[at+1..]` が panic。`extern "C"` 越しなので abort する。現行の Kotlin 呼び出し順では未到達 |
| AU-20 | 実装欠陥（R2） | [main.rs:382](../../apps/cli/src/main.rs#L382)、[:397](../../apps/cli/src/main.rs#L397)、[:418](../../apps/cli/src/main.rs#L418) | `owner-enroll`/`owner-revoke`/`owner-recover` の端末承認要約が対象の鍵・credential を出さない。外部の指示で攻撃者の所有者鍵を登録させ得る |
| AU-21 | 入力上限 | [serve.rs:210-213](../../apps/wiki-server/src/serve.rs#L210-L213) | 2 MiB の行長チェックを `read_line` の後に行うため、改行なし入力で無制限に確保する |
| AU-22 | 入力上限 | [framing.rs:62](../../apps/wiki-lsp/src/framing.rs#L62)、[:88-96](../../apps/wiki-lsp/src/framing.rs#L88-L96) | ヘッダ行が無制限、かつ Content-Length 128 MiB を即確保する |
| AU-23 | 可用性 | [daemon.rs:166-187](../../apps/mote-hud/src/daemon.rs#L166-L187) | IPC が単一スレッド・期限なし・長さ上限なし。1 接続で HUD が二度と開かなくなる |
| AU-24 | セキュリティ（ローカル） | [main.rs:47](../../apps/wiki-server/src/main.rs#L47)、[main.rs:74](../../apps/wiki-gui/src/main.rs#L74) | 既定 socket が world-writable な `/tmp` にあり、他ユーザが先回り bind できる。mote-hud は `XDG_RUNTIME_DIR` を使っており方針が不統一 |
| AU-25 | UI のフリーズ | [neovide.rs:61-63](../../apps/wiki-gui/src/neovide.rs#L61-L63)、[:73-75](../../apps/wiki-gui/src/neovide.rs#L73-L75) | UI スレッドで最大 12 秒超ブロックし、`nvim` 呼び出しに期限が無い |
| AU-26 | 並行性 | [HarmionNodeService.kt:121-172](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt#L121-L172) | `synchronized(ensureGate)` を跨いだ `runBlocking` が binder スレッドを占有し、プール枯渇で他アプリが ANR し得る |
| AU-27 | 状態破壊 | [ConflictsViewModel.kt:488-514](../../android/app/src/main/java/org/harmion/android/ui/ConflictsViewModel.kt#L488-L514) | `runCatching` が `CancellationException` を握りつぶし、キャンセルされた読み込みが新規画面に偽エラーを書く（同型多数） |
| AU-28 | 可用性 | [ApprovalActivity.kt:263-284](../../android/app/src/main/java/org/harmion/android/approval/ApprovalActivity.kt#L263-L284) | 要求元 APK が承認待ち中に更新されると、許可・拒否・閉じる・Back のすべてが同じ署名検査で return し、画面から抜けられない |
| AU-29 | 容量分離 | [query.rs:23-24](../../crates/node/src/query.rs#L23-L24)、[search.rs:25-26](../../crates/node/src/search.rs#L25-L26)、[subscription.rs:19](../../crates/node/src/subscription.rs#L19) | 照会 64・検索 64・購読 16 の枠がプロセス全体で共有され、アプリ単位の分離がない |
| AU-30 | 性能 | [membership_state.rs:71-152](../../crates/node/src/membership_state.rs#L71-L152) | membership 評価が最悪 Θ(n²) で、`state()` は全データコマンドで呼ばれる |
| AU-31 | 性能 | [FolioViewModel.kt:143-192](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L143-L192) | ViewModel コンストラクタ（メインスレッド）で下書き・画像・訪問履歴を全件読む |
| AU-32 | 性能・増大 | [SaveRules.kt:202-279](../../android/folio/src/main/java/org/harmion/folio/SaveRules.kt#L202-L279) | 永続 WriteLog に全体上限が無く、自動保存のたびにメインスレッドで全量 JSON 化する |
| AU-33 | 一貫性 | [connect.rs:113-116](../../crates/net-native/src/connect.rs#L113-L116)、[app.rs:274](../../crates/net-native/src/app.rs#L274)、[oauth_browser.rs:780-802](../../crates/net-native/src/oauth_browser.rs#L780-L802) | `connect-start` の 8 回/分スロットルが、App API では 429 `peer_capacity`、OAuth origin では 400 `invalid_request` になる。自然なのは `connection_capacity` |
| AU-34 | セキュリティ | [oauth_browser.rs:745-778](../../crates/net-native/src/oauth_browser.rs#L745-L778) | Provider WebSocket（`/provider/connect`）が Origin を検査しない。WebSocket は CORS の対象外なので、ticket が漏れると任意の web origin から接続できる。App API 側（[app.rs:393-402](../../crates/net-native/src/app.rs#L393-L402)）と防御水準が非対称 |
| AU-35 | 契約との乖離 | [do_bridge.rs:457](../../crates/worker/src/do_bridge.rs#L457)、[:479](../../crates/worker/src/do_bridge.rs#L479) | Worker の provisioning ブリッジだけ証明書長を 4096 byte に制限。native（[provisioning.rs:239](../../crates/node/src/provisioning.rs#L239)、[membership.rs:12](../../crates/node/src/membership.rs#L12)）は 64 KiB、HMC は 128 KiB。同じ manifest が native では通り Worker では拒否される |
| AU-36 | 容量 | [originals.rs:68-115](../../crates/worker/src/store/originals.rs#L68-L115)、[adapter.rs:52-87](../../crates/store-sqlite/src/adapter.rs#L52-L87) | `original_incoming` のステージング行に TTL・GC が無い。ピン済みピアが最終チャンクを送らず放置すると 1 ハッシュ分（最大 10 MiB）を無期限に保持させる |
| AU-37 | 契約との乖離 | [worker.js:287-298](../../deploy/cloudflare/src/worker.js#L287-L298) | 未設定の Worker が契約の generic 503 ではなく、`env.CLUSTER` などの undefined による未捕捉 TypeError で 500 を返す。fail-closed は保たれている |
| AU-38 | 契約ドリフト | [peer-v1.md:21](../../contracts/peer-v1.md#L21)、[https-peer-v2-draft.md:314-315](../../contracts/https-peer-v2-draft.md#L314-L315)、[interpreter-v1.md:109](../../contracts/interpreter-v1.md#L109) | 契約の数値が実装と不一致。接続数 16→128（[peer.rs:71-74](../../crates/net-native/src/peer.rs#L71-L74)）、期限 15s→45s（[peer_v2.rs:37](../../crates/net-native/src/peer_v2.rs#L37)）、requester 単位の in-flight 枠は未実装、User-Agent は未送信、`contents` 件数上限は 256（[interpreter.rs:24](../../crates/protocol/src/interpreter.rs#L24)） |

## 5. Low（カテゴリ別の抜粋）

- 入力上限: WebSocket の非最小長エンコーディング受理（`protocol/src/websocket.rs`）、`wiki-server` の symlink 追跡 import と深さ・サイズ上限なし（`apps/wiki-server/src/import.rs`）、`parse_position` の u64→u32 切り詰め（`apps/wiki-lsp/src/engine.rs`）、SDK の空文字証明書ピン（`android/sdk/build.gradle.kts`）。
- 契約ドリフト: `contracts/peer-v1.md`・`https-peer-v2-draft.md`・`interpreter-v1.md` の接続数・期限・件数上限・User-Agent が実装と不一致。
- TOCTOU・権限: CLI の recovery code 検証と read の間（`apps/cli/src/main.rs:36-48`）、`provision-manifest --out` が保護書き込みを使わない（`apps/cli/src/main.rs:359-367`）、`keytool -storepass` が argv に載る（`android/scripts/*.sh`）。
- 永続化: `original_incoming` のステージング行に回収経路なし（`crates/worker/src/store/originals.rs`、`crates/store-sqlite/src/adapter.rs`）、wiki-gui のキャッシュ書き込みが非アトミック（`apps/wiki-gui/src/runtime.rs:155-168`）、mote-hud の一時ファイル名が非一意（`apps/mote-hud/src/notifications.rs:62-65`）、`.gitignore` に `/result` が無い。
- wiki-core の不整合: CRLF frontmatter の 1 バイトずれ（`template.rs:20-25`）、インデント幅の解釈がモジュール間で 4/2/1（`outline_edit.rs:26-36` と `document.rs:462-464`）、見出し記号のみの行の扱いが `outline()` と不一致（`document.rs:411-423`）、`!~~~` フェンスの非対称（`document.rs:314-336`）、表の直後の `- item | x` が表の行になる（`document.rs:593-607`）。
- その他: `client` の `reset_required` 後の再購読失敗で復旧不能（`subscription_cache.rs:211-219`）、`client-ffi` の実行中 `subscription_next` に対する `unsubscribe` が効かない（`api/subscriptions.rs:43-88`）、daemon の 2 回目の SIGINT/SIGTERM が無視される（`apps/daemon/src/main.rs:230-238`）、`notes-import` に通知が無い、`wiki-gui` の crate 全体 `#![allow(dead_code)]`、`Delete` が token purpose を検査しない（`crates/node/src/application.rs:770-779`）。
- node の容量・増幅: V1 edit token の basis 行が `get` ごとに basis 長だけ増える（`crates/node/src/application.rs:97-106`、`crates/store-sqlite/src/adapter.rs:1448-1474`）、receipt の 64 MiB 予算超過時の追い出しが他アプリの live な receipt を消し冪等性を破る（`crates/store-sqlite/src/adapter.rs:1509-1545`）、`search::next` が sessions の Mutex を保持したまま DB transaction に入る（`crates/node/src/search.rs:874-875`）。
- Android Folio: 接続 watchdog が `viewModelScope` に launch され、接続ジョブの `cancel()` では止まらない（`android/folio/src/main/java/org/harmion/folio/FolioConnection.kt:138`）。
- mote-hud: 画像変換が単一スレッドの非同期ランタイム上で子プロセスを同期待ちする（`apps/mote-hud/src/photos.rs:33-68`）、`requested` が失敗時に解放されない（`apps/mote-hud/src/photos.rs:258`）、OGP 取得が同期由来の URL で外部 HTTPS を叩く（`apps/mote-hud/src/link_preview.rs:96-125`）、フォント登録失敗が panic になる（`apps/mote-hud/src/ui.rs:8-10`）、通知の一時ファイル名が一意でない（`apps/mote-hud/src/notifications.rs:62-65`）。
- wiki-lsp: 未初期化状態を追跡せず initialize 前の要求に応答する（`apps/wiki-lsp/src/engine.rs:97-127`）、`?` でショートカット一覧を閉じる分岐が到達不能（`apps/wiki-gui/src/shell.rs:140-143`）。
- UI コピー: [AGENTS.md](../../AGENTS.md) の UI Copy Policy に反する説明的文言が Android と wiki-gui に残存する（実装詳細の露出、自明な操作説明）。既存の [ui-copy.md](../ops/ui-copy.md) の行番号は既に無効。

## 6. 良好だった点（確認結果）

- 認可: `get`/`save`/`query`/`search`/`subscribe`/`attachments`/`interpreter`/`export`/`metrics` が同一トランザクション内で認証し、Content 可視性を再判定する。OAuth の redirect は正規化完全一致、code は単回 CAS、refresh は回転する。
- codec: `record`/`membership` は再符号化一致で非正規表現を拒否し、可変長は残量検査後に確保する。`Number` は float を経由せず比較する。
- SQLite: 全クエリがプレースホルダ。`transaction` は `Immediate` で drop 時に rollback。`receive` は cursor 一致検査と冪等受理を 1 トランザクションで行う。起動時の履歴検証は破損を修復せず起動失敗にする。
- Peer v2: pin 解決 → 署名検証 → class 予備認可 → challenge CAS の順で、認証前に状態を作らない。行数・token bucket・TTL が契約と一致する。
- admin: `127.0.0.1:0` のみ bind、Host/Origin 完全一致、定数時間 Bearer、単回 120 秒 token。`Risk::Owner` の全操作が承認要約を通る。
- `ProtectedDir`: `O_NOFOLLOW` + `fstat` で uid/mode/nlink を検査し、書き込みは temp + fsync + rename + ディレクトリ fsync。
- Android: WebView 皆無、`allowBackup=false`、PendingIntent はすべて `FLAG_IMMUTABLE`、TokenStore は Keystore AES-GCM、`NodeClient` は bind 前にノード APK 署名を照合する。
- リポジトリ衛生: 全 action が SHA pin、権限最小化、`Cargo.lock` の git 依存は rev 固定、追跡下の全シェルスクリプトが `set -euo pipefail`、追跡ファイルに秘密情報なし、docs 索引の機械照合は不一致 0。

## 7. 未検証

- Android の実行時挙動（AU-01、AU-02、AU-26、AU-28）は静的読解による推論で、実機・エミュレータ未確認。
- Cloudflare 実環境の isolate 配置（AU-11）と DO の commit 耐久性（AU-10）は未計測。
- `design_checks/worker_sql`・`worker_do`・`oauth_process.py` の現行性は未確認。
- AU-04、AU-30 の実測（証明書投入と評価時間）は未実施。

## 8. 対応方針

- 記録時点では未修正。判断が要るのは AU-06（ハーネスの期待と起動時同期のどちらを変えるか）と AU-16（`wiki-gui` 系を Nix 配布対象にするか、文書を「対象外」に直すか）。
- それ以外は実装の欠陥なので、該当箇所の修正と回帰テストの追加で閉じる。
- 判断は設計文書へ移し、この記録には経緯だけを残す。

## 9. 修正（2026-12-20、同日）

監査の後に判断と修正を行った。Folio Desktop が保留中のため `apps/wiki-gui`・`apps/wiki-server`・`apps/wiki-lsp` へのみ依存する項目は保留し、Folio Android が使う `crates/wiki-core` と `crates/folio-ffi` は修正した。

- 保留: AU-08、AU-16、AU-21、AU-22、AU-24、AU-25、および wiki-gui / wiki-server / wiki-lsp の UI コピー。
- 起動時同期（AU-06 / AU-07）: 所有者の判断で、到達不能のバックオフだけを起動時に引き継ぎ、正常なピアは起動ラウンドで試す方式にした（`docs/apps/node/design.md`）。これに合わせて `design_checks/two_process_sync.py` と `recovery_process.py` が通り、`design_checks` のハーネス自体は書き換えていない。
- 修正した主な項目: AU-01・AU-02（Android の FGS と exported サービス）、AU-03・AU-19（非境界スライスと FFI、wiki-core の Low）、AU-04・AU-29・AU-30（membership と容量）、AU-05（mote-hud の通知）、AU-09〜AU-11・AU-33〜AU-38（Worker / DO / 契約）、AU-12〜AU-15・AU-17・AU-18（CI・flake・文書・ライセンス）、AU-20（R2 承認要約）、AU-23（HUD の IPC）、AU-26〜AU-28・AU-31・AU-32（Android）、その他の Low。
- 検証中に見つけて直したもの: `design_checks/oauth_process.py` が D-45（refresh の 120 秒再送猶予、2026-12-02 の `09a92c8`）に追従しておらず失敗していたため、猶予内の再送が新しい組を返し系列を維持する契約に合わせた（実装は変更なし）。これも `design_checks` が CI から回っていなかったことによる陳腐化である。

### 残った制限

- **AU-04 は部分的**。退役・競合ピアの自己署名 Admit は実効予算（非退役 member 数）を消費せず、実効予算が満杯でも Retire / Dismiss は別枠で受理される。無言ドロップをやめたため受信順序依存も解消した。一方、非実効記録の予算（16,384）は単一 issuer の単位クォータを持たないため、ピン済みの退役ピアがここを満杯にすると、後続ページが `InvalidRequest` で拒否され続け、同じページに含まれる有効な記録も届かなくなる（`crates/node/src/membership_state.rs` の `apply_bounded`、`crates/net-native/src/membership_sync.rs` の再送）。また issuer 単位の証明書クォータは生涯上限で退役しても解放されず、active ピアは偽の sub-issuer の木で member 予算を埋められる。この 3 点は、アプリ層の上限調整ではなく証拠の compact / 飛ばし ACK / issuer 系列番号などのプロトコル判断が要る。[membership.md](../core/membership.md) の「退役した鍵による可用性妨害を完全には防がない」制限と同根である。
- **AU-28 は許容したトレードオフ**。署名再検査と応答待ちに依存せず画面を閉じる。閉じた後の拒否通知は best-effort で、enforce ノードでは端末の所有者確認を要求できずノードに届かない（失敗はログに残し、pending は 5 分で消える）。[design.md](../apps/node/design.md) に記載した。
- **AU-10 / AU-11** の耐久 flush と isolate 共有は、ローカル workerd probe では確認したが実 Cloudflare では未確認。AU-01・AU-02・AU-26・AU-28 の Android 実行時挙動、AU-36 の GC 周期は実機・実運用で未確認。AU-36 の Worker（15 分）と native（24 時間）の TTL 差は明記のみ。

### 検証

- `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`（rustls の非推奨は crate ごとの `crypto_provider()` ヘルパーに集約）、`cargo nextest run --workspace --locked --no-fail-fast` が成功（764 passed、1 skipped）。fmt・clippy のゲートは CI に追加した。
- Android: `:app`・`:sdk`・`:mote`・`:folio` のコンパイルと単体テスト、`:app:lintDebug`、SDK の release 証明書ピン（欠落で失敗・大文字指定の正規化）を確認。
- `design_checks`: `model_check.py`（492 順列）、`two_process_sync.py`・`recovery_process.py`・`multi_process_sync.py`・`membership_process_sync.py`（HTTPS と `--iroh`）、`restore_process.py`、`admin_process.py`、`connect_process.py`、`export_process.py`、`oauth_process.py`、`linux_service.py`、`worker_do/check.py`、`worker_sql/check.py` がすべて PASS。
- `nix flake check --no-build --all-systems`、`nix build .#default`、`scripts/generate-third-party-notices.sh --check`、`perl scripts/check-doc-links.pl`（broken 0）が成功。

### 追記（2026-12-20）

AU-04 の残る 3 点は、所有者の判断で v1 では修正せず、信頼できるノードだけを参加させる運用で避けることにした（D-49、[membership.md](../core/membership.md#制限として残すもの)）。改造する場合はプロトコル v2 で、issuer 単位の署名付き系列番号と証明の畳み込み、飛ばした記録を伝える ACK を入れる。

### 追加修正（2026-12-20）

監査の残件のうち、次を追加で修正した。

- CI の Rust テストを `cargo nextest run --workspace --locked --no-fail-fast` に変更し、README と [shipping.md](../ops/shipping.md) の `cargo test` 記載を揃えた。
- [nightly-deps.yml](../../.github/workflows/nightly-deps.yml) を追加し、毎日 `google/osv-scanner-action`（reusable workflow、v2.8.0 を SHA pin）による OSV スキャンと、`DeterminateSystems/update-flake-lock`（v29 を SHA pin）による `flake.lock` 更新 PR を実行する。`design_checks` は CI に接続しない（所有者の判断）。shipping.md の main / nightly の記述も実装に合わせた。
- `android/scripts/` の `keytool` 呼び出しを `-storepass:env` / `-keypass:env` に変更し、パスワードを argv に載せないようにした。
- `android/app` の UI コピー方針違反を削除・短縮した（`ApprovalActivity` の重複説明と差分なし表示、`Settings` の「停止まで」）。
- `harmion-node` に `test-seam` feature を追加し、`apply_bounded` / `receive_bounded` を feature 有効時だけ公開するようにした。`harmion-store-sqlite` のテスト用 dev-dependency でのみ有効になる。

検証: `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo nextest run --workspace --locked --no-fail-fast`（764 passed、1 skipped）、`gradle -p android :app:compileDebugKotlin :app:testDebugUnitTest :app:lintDebug`（成功）、workflow の YAML パースとスクリプトの `bash -n`、doc link と notices の確認。GitHub Actions 上での実際の実行はしていない。
