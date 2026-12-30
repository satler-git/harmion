# Harmion MCP サーバー（A-3）Step 1〜2b の実装（2026-12-30）

状態: 記録
対象: Harmion MCP サーバー（`apps/mcp`）の Step 1〜2b（設計・標準/Interpreter ツール・Streamable HTTP・`serve`・実ノード E2E）
最終更新: 2026-12-30
正となる実装: [apps/mcp/src/server.rs](../../apps/mcp/src/server.rs)、[apps/mcp/src/service.rs](../../apps/mcp/src/service.rs)、[apps/mcp/src/main.rs](../../apps/mcp/src/main.rs)、[docs/apps/mcp/design.md](../apps/mcp/design.md)

## 経緯

- roadmap の A-3 は、Harmion MCP サーバーを通常の Harmion App API クライアントとして実装し、Interpreter v2 の manifest と `interpreter-list` / `watch` / `call` を MCP のツール定義へ写す作業である。管理プレーン権限は与えず、既定の書き込み grant は `write: kinds: ["agent"]` のみとする。
- Step 1 で設計正本、クレート骨格、`auth`（資格情報・`ClientFactory`）、`connect`（統合接続フロー）、`naming`、`catalog`（`interpreter-list`/`describe`/`watch` 同期）、`connect` / `status` CLI を実装した。
- Step 2a で標準 6 ツール（`harmion_search` / `get` / `query` / `create` / `edit` / `delete`）、動的 `interp_*` ツールの実行、`displays[]` の MCP content 写像、`structuredContent`、`_meta`、エラー JSON、`interpreter_mismatch` 時のカタログ単体再取得、`invocation_id` によるキャンセル、`McpService` の呼び出し表を実装した。
- Step 2b で `/mcp` の Streamable HTTP サーバー、`serve` サブコマンドの実体化、`ClientFactory` ベースの本番アダプタ、HTTP/セキュリティ結合テストと一時ローカル Harmion ノードを使った E2E テスト、ドキュメント同期を完了した。

## 決定

- **権限境界**: サーバーはノードの `Read<Filter>` / `Write<Filter>` / `call_patterns` をそのまま使う。`agent` kind の境界はノードが強制する（作成は After、編集は Before/After、削除は Before）。アプリ側で `wiki` 固定や削除禁止は課さない。既定の書き込み grant は `agent` のみで、`agent` を持たない既存 Content の編集・削除・後付け `agent` 化はノードが 403 `forbidden` で拒否する。Folio ページの推奨規約（`kinds: ["wiki","agent"]`、`wiki.title`、`wiki.type="page"`、`wiki.schema=1`）はツール説明で案内するが強制しない。
- **読み取り専用と編集トークン**: `serve --read-only` または保存済み資格情報の `write` grant が無い場合、書き込み 3 ツールを露出せず、直接 `tools/call` しても `read_only`（`isError: true`）で拒否する。`harmion_get` は書込み可能な接続では既定で `get` を呼び編集トークンを発行し、`include_edit_token: false` で表示専用 `get_read_only` を呼ぶ。読み取り専用接続では常に表示専用 API を使い、`include_edit_token: true` は `read_only` エラーにする。`harmion_query` も読み取り専用接続では `query_read_only` / `query_next_read_only` を使う。
- **標準 6 ツールの引数**: `harmion_search`（`text`/`cursor`、`fields`、`condition`、`limit` 1〜32 既定 10、`cursor`）、`harmion_get`（`content_id`、`include_edit_token`）、`harmion_query`（`condition`、`limit`、`cursor`）、`harmion_create`（必須 `kinds`、任意 `content_id`/`request_id`/`body`/`attributes`；`agent` を暗黙に追加しない）、`harmion_edit`（`content_id`/`edit_token` 必須、任意 `request_id`/`body`/`attributes`（`value` または `absent: true`）/`kinds`（`add`/`remove`））、`harmion_delete`（`content_id`/`edit_token` 必須、任意 `request_id`）。標準ツールに `outputSchema` は付けず、`additionalProperties: false` で厳格に検証する。
- **Interpreter ツール**: `status == approved` のみ露出し、名前は `/` を `__` に置換して `interp_*` とする。衝突・128 文字超・`harmion_*` 予約名は fail-closed で除外し、除外理由をカタログに保持する。`input_schema` は manifest をそのまま `inputSchema` に使い、`outputSchema` は露出しない。呼び出しは `provider_id` と `manifest_digest` をピン留めし、409 `interpreter_mismatch` ではカタログを単体再取得してエラーを返し、自動再試行しない。`displays[]` は `text/plain`/`text/markdown` をテキスト content、`image/png`/`jpeg`/`webp`（base64）を対応 `mimeType` の image content（`alt` があれば先頭テキスト）へ写像し、object `data` は `structuredContent`、空 displays / 非 object data は JSON テキスト、`partial`/`watermark` は `_meta` に入れる。
- **403 の文脈分離**: 書き込み拒否は `agent` kind と `Write<Filter>` を説明する。読み取り 403 は `Read<Filter>`、Interpreter 呼び出し 403 は `call_patterns` とプロバイダ可用性を説明し、`agent` が必要だと誤誘導しない。
- **本番アダプタ**: `FactoryDataApi` と `FactoryInterpreterApi` は `ClientFactory` を保持し、各メソッド呼び出しごとに独立した `Client` を生成する。長時間の `watch`/`call` が他の呼び出しや `cancel` をブロックせず、資格情報更新は共有 `RefreshGate` で直列化する。
- **Bearer 認証**: トークンは `--token` → `HARMION_MCP_TOKEN` → 起動時の 32 バイト乱数（64 桁 hex、stderr へ表示、標準出力・ディスクへ出さない）の順で解決する。認証は SHA-256 ダイジェストの定数時間比較で行い、欠落・不一致は `401` と `WWW-Authenticate: Bearer` を返す。`--allow-unauthenticated` は明示時のみ許可し、非 loopback bind との併用は起動時に拒否する。
- **Origin 検証**: `Origin` がある場合は `http://localhost[:port]`、`http://127.0.0.1[:port]`、`http://[::1][:port]` のみ許可し、それ以外・重複・`null`・`https` は `403` で拒否する。`Origin` の無い非ブラウザクライアントは Bearer 認証を条件に許可する。
- **ボディ上限**: `POST /mcp` は 4 MiB を上限とし、`Content-Length` とストリーム読み込みの両方で超過を `413` にする。
- **セッションと SSE**: `initialize` 成功時に 64 桁 hex の `Mcp-Session-Id` を発行する。セッションは最終利用時刻・進行中 `request_key` 集合・bounded SSE チャネル（容量 64）・閉鎖通知を持つ。上限 64、30 分 idle の整理、上限超過時は最古を閉じる。`initialize` 以外の POST / GET / DELETE は ID 欠落・空・重複を `400`、未知を `404` にする。`GET /mcp` は `Accept: text/event-stream` 必須（無いと `406`）で、`Catalog` の watch 変更を `notifications/tools/list_changed` として配信し、接続時コメントと 15 秒 keep-alive を送る。`DELETE /mcp` はセッションを閉じて SSE を終了し、進行中呼び出しへキャンセルを送って `204` を返す。
- **JSON-RPC**: `initialize` は `2025-11-25` / `2025-06-18` / `2025-03-26` をネゴシエートし未対応は `2025-11-25` を返す。`notifications/initialized` と `notifications/cancelled` は `202`、`ping` は `{}`、`tools/list`、`tools/call` を実装する。パース失敗 `-32700`、バッチ・不正形式 `-32600`、未知メソッド `-32601`、パラメータ不正 `-32602`。`request_key` は `{session_id}:{jsonrpc_id}` でセッション単位に一意化する。
- **キャンセル**: `notifications/cancelled` は `params.requestId` からセッションスコープの `request_key` を組み立てて `cancel_request` を呼ぶ。HTTP 接続切断で `tools/call` Future が drop されると `CallGuard` が非同期に `cancel_request` を実行して `interpreter-cancel` を送る。`cancel_request` は対象の呼び出し表エントリを送信前に取り除く。`DELETE` とセッション整理も同じ経路で進行中呼び出しをキャンセルする。
- **実 E2E テスト構成**: 一時ローカルノードはテストプロセス内で `harmion-store-sqlite` のインメモリ DB、`harmion-net-native` の App API UDS サーバー、`application::issue_app` で発行した通常アプリ資格情報を使って起動する。`harmion-mcp` は実バイナリを `--bind 127.0.0.1:0` で起動し、stderr の listening 行からアドレスを得る。Provider は `ProviderClient` で登録・attach し、呼び出し・キャンセルをテストから制御する。

## 変更範囲

- `apps/mcp/Cargo.toml`: `apps/mcp` の依存追加（worktree 既存の workspace クレートのみ。`bytes` / `futures-util` / `http-body-util` / `hyper` / `hyper-util` / `sha2` / `subtle` / `tokio` features とテスト用 `harmion-node` / `harmion-net-native` / `harmion-store-sqlite` / `harmion-protocol` / `tempfile`）。
- `apps/mcp/src/adapters.rs`: `ClientFactory` ベースの `FactoryDataApi` / `FactoryInterpreterApi`。
- `apps/mcp/src/server.rs`: Streamable HTTP `/mcp`（認証・Origin・ボディ上限・セッション・SSE・JSON-RPC・キャンセル・グレースフル停止）。
- `apps/mcp/src/service.rs`: `cancel_request` の呼び出し表クリーンアップ。
- `apps/mcp/src/error.rs`: `ErrorContext` による 403 メッセージの文脈分離とテスト。
- `apps/mcp/src/tools/standard.rs`、`apps/mcp/src/tools/interpreter.rs`: エラー文脈の適用。
- `apps/mcp/src/main.rs`: `serve` のオプション整備・起動処理・シグナル停止・CLI テスト。
- `apps/mcp/src/lib.rs`: `adapters` / `server` モジュール公開。
- `apps/mcp/tests/common/mod.rs`、`apps/mcp/tests/http_security.rs`、`apps/mcp/tests/e2e_node.rs`: HTTP/セキュリティ結合テストと実ノード E2E テスト。
- `docs/apps/mcp/design.md`: 実装済み状態への更新と実仕様（編集トークン扱い、引数・条件 JSON、`_meta`・エラー JSON、認証・Origin・SSE・セッション）の同期。
- `docs/roadmap.md`: A-3 の進捗（サーバー本体・E2E 完了、配布整備が残り）を反映。
- `docs/README.md`: MCP 設計文書の状態と本記録の索引登録。

## E2E 検証結果

- HTTP/セキュリティ（`apps/mcp/tests/http_security.rs`）: トークンなし 401・誤トークン 401・正トークン 200 と protocolVersion ネゴシエーション、無認証 loopback モード、非 loopback bind + `--allow-unauthenticated` の起動拒否（実バイナリ）、不正 Origin 403 と許可 Origin / Origin なし、セッション欠落 400 / 未知 404 / `DELETE` 204 と SSE 終了、JSON-RPC パース・バッチ・不正形式・未知メソッド・引数不正、4 MiB 超 `413` を確認した。
- 実ノード E2E（`apps/mcp/tests/e2e_node.rs`）:
  - `Read<all>` / `Write<kinds: ["agent"]>` / `call_patterns: ["*"]` の接続で `initialize` → `notifications/initialized` → `tools/list`（標準 6 ツール）を確認。
  - 専用 `agent` kind 境界: `harmion_create`（`kinds: ["wiki","agent"]`、`wiki.title`、`wiki.type="page"`、`wiki.schema=1`）→ `harmion_get` で `edit_token` 取得 → `harmion_search` / `harmion_query` でヒット → `harmion_edit` → `harmion_delete` を確認。別アプリ作成の `kinds: ["wiki"]` ページは `harmion_get` で読めるが、`harmion_edit` / `harmion_delete` / `agent` 後付けは実ノードから 403 `forbidden` となり、MCP ツール結果は `isError: true` で `write denied` と `agent` の説明を含む。`harmion_create` の `kinds: ["wiki"]`（`agent` なし）も 403 `forbidden` になった。
  - 動的 Interpreter 露出と SSE: `GET /mcp` の SSE を開いたまま Provider を登録・attach すると `notifications/tools/list_changed` が届き、`tools/list` に `interp_wiki__links` が現れた。`tools/call` で `content[]`（text + image）と `structuredContent`、`_meta`（`provider_id`、`manifest_digest`、`invocation_id`、`partial: true`、`watermark: "cursor-1"`）が期待通り返ることを確認した。
  - キャンセル: 実行中の Interpreter 呼び出しに `notifications/cancelled` を送ると Provider へ `interpreter.cancel` が伝播し、ツール結果は `interpreter_cancelled` になった。HTTP 接続を応答前に切断した場合も Provider へキャンセルが伝播した。`DELETE /mcp` は進行中呼び出しをキャンセルして 204 を返し、SSE を終了させた。
  - `--read-only` 起動では `tools/list` に書き込み 3 ツールが出ず、直接 `tools/call` しても `read_only` で拒否され、読取りツールのクエリは編集トークンなしで動作した。`SIGTERM` で終了コード 0 のグレースフル停止を確認した。
  - トークンソース: `HARMION_MCP_TOKEN` 環境変数、自動生成（64 桁 hex を stderr 表示）、`--allow-unauthenticated`（loopback）を実バイナリで確認した。
- テスト専用の一時ノードは `tempfile` の `/tmp` 配下に 0700 ディレクトリを作り、`connection.json` / `credentials.json` を 0600 で書き、インメモリ SQLite と UDS App API サーバーをテストランタイム内で動かした。

## 検証結果

- `nix develop --command cargo nextest run -p harmion-mcp`: 77 tests run, 77 passed, 0 skipped（lib/bin 67 + `http_security` 6 + `e2e_node` 4）。
- `nix develop --command cargo clippy -p harmion-mcp --all-targets -- -D warnings`: 成功（警告なし）。
- `nix develop --command cargo fmt -p harmion-mcp -- --check`: 成功（差分なし）。
- `perl scripts/check-doc-links.pl`: checked 1031 links in 186 files; broken: 0（終了コード 0）。

## 関連文書

- [design.md](../apps/mcp/design.md) — Harmion MCP サーバーの正本設計
- [roadmap.md](../roadmap.md) — A-3 / A-4
- [interpreter-v2.md](../../contracts/interpreter-v2.md) — Interpreter v2 契約
- [app-api.md](../core/app-api.md) — App API の接続・取得・保存契約

## Step 3: 配布整備（2026-12-30 追記）

### 変更

- `Cargo.nix` / `crate-hashes.json`: `nix develop --command crate2nix generate --no-embed-lib --no-crate2nix-lib-default` で再生成し、`harmion-mcp` を workspace member としてビルド可能にした（`Cargo.nix` は +119 行、`crate-hashes.json` は差分なし）。
- `flake.nix`: `harmion-mcp` パッケージを追加し、`packages` の `inherit` と `default` の `buildEnv` に含めた。`extraInstall` で `share/systemd/user/harmion-mcp@.service` と `share/licenses/harmion-mcp/THIRD-PARTY-NOTICES.txt` を同梱する。
- `deploy/systemd/harmion-mcp@.service`: 新規作成。`Wants=` / `After=harmion@%i.service`、`EnvironmentFile=%h/.config/harmion/mcp-%i.env`、既定 bind のまま `--allow-unauthenticated` を付けない `ExecStart`、`Restart=on-failure`、`StartLimitIntervalSec=0` を持つ。
- `scripts/harmion-update`: バイナリ symlink 一覧に `harmion-mcp`、`--systemd` の配置対象に `harmion-mcp@.service`、`--restart` の対象に導入済みの `harmion-mcp@<instance>.service`（`systemctl --user cat` で存在確認し、無ければスキップ）を追加した。
- `scripts/generate-third-party-notices.sh` / `licenses/harmion-mcp/THIRD-PARTY-NOTICES.txt`: `apps/mcp/Cargo.toml` を生成対象に追加し、`licenses/harmion-mcp` を生成した。
- `docs/ops/linux-service.md`: MCP の初回 `connect`、0600 のトークン環境ファイル作成、unit の有効化・確認、URL と `Authorization: Bearer` ヘッダを使うクライアント接続例を追加した。
- `docs/apps/mcp/design.md`: 状態を `実装済み` に更新し、Step 3 の Nix パッケージ・systemd unit・ライセンス同梱・`harmion-update` 統合と運用手順への参照を追記した。
- `docs/roadmap.md`: A-3 を完了（2026-12-30）に更新した。A-4 は `agent` kind 外の承認付き書き込みとして次期項目に残した。
- `docs/README.md`: `apps/mcp/design.md` の状態を `実装済み` に更新した。

### 決定

- **トークン環境ファイル**: `%h/.config/harmion/mcp-%i.env` を（instance ごとに）必須の `EnvironmentFile` とする。未配置なら systemd が起動を失敗させ、サーバーが自動生成トークンを journal に出す経路へ落ちない。内容は `HARMION_MCP_TOKEN=<64 桁小文字 hex>`、mode 0600。unit の `ExecStart` に `--token` は書かない。
- **bind と認証**: unit は `harmion-mcp serve --node "%h/.local/share/harmion/%i"` のみを実行し、既定の `127.0.0.1:8787` と Bearer 認証必須を維持する。`--allow-unauthenticated` は既定で付けない。
- **再起動条件**: `Restart=on-failure`（5秒後）と `StartLimitIntervalSec=0`。ノード起動前や `connect` 承認前に開始が失敗しても打ち切らず、接続後に起動できる。`harmion-update --restart` では `harmion-wiki@` と同じく `systemctl --user cat` で unit の導入を確認してから `reset-failed` と restart を行うため、未導入・未有効化インスタンスで失敗しない。

### 検証結果

- `nix build .#harmion-mcp --no-link`: 成功（終了コード 0）。出力 `/nix/store/xfi1jbfq19ng6jgw4b1q86jhs7wcjgkj-harmion-mcp-0.5.0` に `bin/harmion-mcp`、`share/systemd/user/harmion-mcp@.service`、`share/licenses/harmion-mcp/THIRD-PARTY-NOTICES.txt` があり、出力バイナリの `--help` が通った。
- `nix build .#default --no-link`: 成功（終了コード 0）。`default` の `bin/harmion-mcp`、`share/systemd/user/harmion-mcp@.service`、`share/licenses/harmion-mcp` を確認した。
- `nix develop --command cargo nextest run -p harmion-mcp --locked`: 77 tests run, 77 passed, 0 skipped（終了コード 0）。
- `nix develop --command cargo clippy -p harmion-mcp --all-targets -- -D warnings`: 成功（警告なし、終了コード 0）。
- `bash -n scripts/harmion-update`: 構文エラーなし（終了コード 0）。
- `perl scripts/check-doc-links.pl`: `checked 1037 links in 186 files; broken: 0`（終了コード 0）。
- `nix develop --command scripts/generate-third-party-notices.sh --check`: `third-party notices are current`（終了コード 0）。
- `systemd-analyze --user verify`（一時実行ファイルと `harmion@` stub を使い、実行はしない）: 終了コード 0。
