# Harmion MCP サーバーの設計

状態: 設計 / 対象: Harmion MCP サーバー（`apps/mcp`、A-3 / A-4）
最終更新: 2026-12-30
正となる実装: [apps/mcp](../../../apps/mcp)

この文書は Harmion MCP サーバー（`harmion-mcp`）の権限境界、トランスポート、露出ツール契約、カタログ同期を定める。A-3 の正本であり、A-4 の書き込み経路は §1 で境界を定める。

## 1. 位置づけと権限境界

- `harmion-mcp` は通常の Harmion App API クライアントであり、管理プレーンの権限を持たない。接続と資格情報は通常のアプリと同じ統合フロー（[App API の接続](../../core/app-api.md)）で得る。
- 既定の統合接続（`connect-start` version 3 offer）は次の grant を要求する。

| grant | 既定 | CLI |
|---|---|---|
| `read` | `all`（kind 絞り込み可） | `--read`（既定 `all`、カンマ区切りで kind） |
| `write` | `kinds: ["agent"]` | `--write-kind`（既定 `agent`、複数可）。`--read-only` で `write: None` |
| `call_patterns` | `["*"]` | `--call-pattern`（既定 `*`、複数可）。`--no-interpreters` で空配列 |
| `provide_patterns` | `[]` | 固定（フラグなし） |
| `providers` | `[]` | 固定（Provider manifest を登録しない） |

接続名は `--name`（既定 `harmion-mcp`）。`provider_replace` は常に `false` とする。

### `agent` kind による技術的隔離

書き込みの境界はアプリ側の制限ではなく、ノードの `Write<Filter>` が強制する。

- 作成は After（作成後の kind 集合）だけで検査する。
- 編集は Before と After の両方で検査する。
- 削除は Before で検査する。

既定の `write: kinds: ["agent"]` では、`agent` を持たない既存のユーザー資産（`wiki` / `mote` 等）への変更、削除、および既存 Content への後付け `agent` 化（Before に `agent` が無い編集）はノードが 403 `forbidden` で拒否する。したがって MCP サーバーはアプリ側で `wiki` 固定や削除禁止といった追加制限を課さず、Harmion の汎用 Content モデルをそのまま露出する。削除は履歴から復元できる。

Folio のページとして作成する場合の推奨規約（`kinds: ["wiki", "agent"]`、`wiki.title`、`wiki.type = "page"`、`wiki.schema = 1`）は、書き込みツールの説明で案内する。サーバーはこの規約を強制しない。

`agent` kind 外のユーザー資産への書き込み経路は、A-4 で R2 相当の承認（管理プレーンの challenge と所有者署名）を伴う別経路として分離する。A-3 の書き込みツールは `agent` kind の範囲に留まる。

## 2. トランスポート（MCP Streamable HTTP）

- 単一エンドポイント `/mcp` を提供する。
  - `POST /mcp`: JSON-RPC の要求を受け付け、JSON-RPC 応答（JSON または SSE）を返す。
  - `GET /mcp`: SSE でサーバー通知（`notifications/tools/list_changed` 等）を配信する。
  - セッション管理（`Mcp-Session-Id`）を持つ。
- 認証はすべてのリクエストで `Authorization: Bearer <token>` を必須とし、不一致・欠落は 401 で拒否する。トークンは `serve --token` で渡す。省略時は起動時に 32 バイトの乱数を生成し、標準エラーへ一度だけ表示する（ディスクへ保存しない）。比較は定数時間で行う。
- 既定の bind は `127.0.0.1:8787`（`serve --bind`）。既定では loopback のみを待ち受ける。
- `Origin` ヘッダーが存在する場合は同一 loopback の許可オリジン（`http://127.0.0.1:<port>` / `http://localhost:<port>`）だけを許可し、それ以外は 403 とする。`Origin` ヘッダーを持たない非ブラウザのローカルクライアントは Bearer 認証を条件に許可する。DNS リバインディング対策として、許可オリジンは実際の待ち受けアドレスから決める。
- MCP のプロトコル処理（セッション・ツール一覧・ツール呼び出し・通知）をトランスポートから分離し、将来の `stdio` サブコマンド追加を妨げない構成にする。stdio は追加時に同じプロトコル層を使う。

## 3. 露出ツール契約

### 標準ツール（`harmion_*` 予約）

標準ツール名は `harmion_*` を予約し、次の6つを固定とする。

| ツール | 種別 | 呼び出す App API |
|---|---|---|
| `harmion_search` | 読み取り | `search` |
| `harmion_get` | 読み取り | `get`（表示専用、編集トークンを発行しない） |
| `harmion_query` | 読み取り | `query`（表示専用、編集トークンを発行しない） |
| `harmion_create` | 書き込み | `save` の Create |
| `harmion_edit` | 書き込み | 編集トークン取得後の `save` の Edit |
| `harmion_delete` | 書き込み | 編集トークン取得後の `save` の Delete |

書き込みツールは、保存済み資格情報の grant に書き込み権限がある場合だけ露出・受理する。`--read-only` で接続した場合は `harmion_create` / `harmion_edit` / `harmion_delete` を露出しない。書き込みは呼び出し直前に `get` で編集トークンを取り、`save` する。標準ツールの引数と応答は App API の契約に沿って JSON をそのまま反映し、Folio ページ作成の推奨規約を `harmion_create` の説明に含める。

### 動的 Interpreter ツール

- `interpreter-list` で見える `status == approved` の登録だけを露出する。`pending` / `revoked` / `superseded` / `unregistered` は露出しない。
- ツール名は `interp_<変換名>` とする。変換は決定的で、Interpreter 名の `/` を `__` に置き換える（例: `wiki/links` → `interp_wiki__links`、`wiki/graph/2hop` → `interp_wiki__graph__2hop`）。MCP ツール名の制約（`[A-Za-z0-9_.-]`、1〜128 文字）を満たさない名前は露出しない。
- 変換結果が衝突する場合、128 文字を超える場合、`harmion_*` 予約名に当たる場合は fail-closed とする。衝突した全該当エントリを除外し、警告ログを出し、除外情報（元の名前・衝突したツール名・理由）をカタログに保持する。除外は入力順に依存せず決定的であり、`harmion_*` と衝突する動的ツールは絶対に露出しない。
- `input_schema` は manifest の `input_schema` をそのまま MCP の `inputSchema` に使う。`title` / `description` / `examples` も manifest から写す。`outputSchema` は当面露出しない（ノードは `output_schema` の JSON Schema 検証を行っておらず、`data` が object でない場合にクライアント側の検証エラーを招くため）。
- 呼び出しはカタログが保持する `provider_id` と `manifest_digest` の両方を必ずピン留めして `interpreter-call` に渡す。409 `interpreter_mismatch` を受けたら `interpreter-describe` を再取得してカタログを更新し（[カタログ同期](#5-カタログ同期の設計) の `refresh_provider`）、その呼び出しはエラーとして返す。自動再実行はしない。
- 応答の `displays[]` を MCP の `content[]` へ写像する。`text/plain` / `text/markdown` はテキスト content、`image/png` / `image/jpeg` / `image/webp`（base64）は対応する `mimeType` の image content にする。`data` が JSON object のときは `structuredContent` にも併記する。`displays` が空のときは `data` を JSON テキストとして `content[]` にも返す。`data` が object でない場合も JSON テキストとして返す。
- `interpreter-watch` をバックグラウンドで long-poll し、`watch_epoch` / `sequence` を追跡する。`reset_required: true` または `changed: true` で再同期し、公開ツール一覧（名前・digest・説明・スキーマ・接続状態）が実際に変化したときだけ MCP の `notifications/tools/list_changed` を配信する。
- 呼び出し元が採番した 32 バイト hex の `invocation_id` を `interpreter-call` に渡す。MCP のキャンセル（`notifications/cancelled`）を受けたら同じ `invocation_id` で `interpreter-cancel` を送る。長時間の `watch` / `call` が `cancel` や他の呼び出しをブロックしないよう、リクエストごとに独立した `Client` を使う。

## 4. 資格情報と接続

- 資格情報は `<state_dir>/credentials.json` に保存する。ディレクトリは所有者限定（0700）、ファイルは `ProtectedDir` により 0600 で原子的に置き換える。トークンはログ・`status`・エラーに出力しない。
- `--state-dir` を省略した場合は `--node` と同じディレクトリを使う。`--node` は `connection.json` を持つ Harmion ノードのディレクトリである。
- refresh token は使用ごとに回転する。サーバー全体で `RefreshGate::shared()` の単一フライトを使い、`credentials.lock` でプロセス間の回転を直列化する。リクエストごとに `FileCredentialSource` から最新の資格情報を読み込んだ独立 `Client` を作る。
- `connect` は `Client::anonymous` → `connect-start`（v3 offer）→ `connect-status` ポーリング → `connect-complete` → `token_exchange` の順に進む。旧資格情報が存在し `client_id` が異なる場合は、新資格情報を保存する前に旧資格情報で `revoke_self` を呼ぶ（D-46）。失敗しても新接続は成立させ、警告を出す。ctrl-c とタイムアウトでは保留中の要求を `connect-cancel` で取り下げる。
- `status` は保存済み資格情報（トークンなし）、接続先、可視 Interpreter ツール一覧（MCP ツール名・元の名前・`connected`・`manifest_digest`）と除外情報を表示する。
- `serve` は `--node`、`--state-dir`、`--bind`（既定 `127.0.0.1:8787`）、`--token` を受け付ける。A-3 Step 1 では CLI 契約だけを固定し、明示的な未実装エラーを返す。HTTP サーバー本体とツール実行は Step 2 で実装する。

## 5. カタログ同期の設計

- `CatalogSnapshot` は `watch_epoch`、`sequence`、`tools: BTreeMap<tool_name, CatalogEntry>`、除外リスト（`excluded`）を保持する。`CatalogEntry` は `provider_id`、元の `name`、`title`、`description`、`reads`、`input_schema`、`examples`、`manifest_digest`、`connected`、`max_concurrency` を持つ。
- 取得は `interpreter-list` を呼び、`status == approved` の項目だけを対象にする。既存カタログの項目と `(provider_id, manifest_digest)` が一致する場合は `interpreter-describe` を省略し、`input_schema` と `examples` を再利用する。新規または digest が変化した項目だけ `interpreter-describe` を呼ぶ。`connected` 等の一覧側の値を最新として反映する。
- 一覧後の `interpreter-describe` が別の `provider_id` / `manifest_digest` を返した場合は、別世代のスキーマを混ぜないよう同期をエラーにする（次の同期でやり直す）。`describe` が `approved` 以外になっていた場合はその項目を公開しない。
- `refresh_provider(provider_id)` は 409 `interpreter_mismatch` 後の単体再取得用に、その `provider_id` だけを `interpreter-describe` で取り直し、カタログの該当項目を更新・削除する。`interpreter-list` は呼ばない。
- 変更通知は `tokio::sync::watch` で購読者へ配信する。`watch_epoch` / `sequence` の更新や同等のツール一覧の再取得では通知せず、公開ツール一覧（`tools` の内容）が変化したときだけ通知する。
- バックグラウンド監視ループは現在の `watch_epoch` / `sequence` で `interpreter-watch` を long-poll する（`wait_ms` は最大 20,000）。`reset_required: true` または `changed: true` で再同期し、エラーは 250ms から 30 秒の指数バックオフで再試行する。ウォッチ解除・終了はタスクの中断で行う。
- テスト容易性のため、ノード呼び出しは `InterpreterApi` トレイト（`list` / `describe` / `watch`）で抽象化する。実装は `harmion_client::Client` とテスト用モックの2つを提供する。

## 6. A-3 の実装範囲と Step 2 への引き継ぎ

A-3 Step 1 では次を実装する。

- この設計文書の正本化とドキュメント登録。
- `apps/mcp` クレート骨格、`auth` / `connect` / `naming` / `catalog`、`connect` / `status` CLI、`serve` の引数契約と未実装エラー。
- 命名・接続 offer・資格情報・カタログ同期・watch 通知・単体再取得の回帰テスト。

Step 2 では次を実装する。

- `/mcp` の Streamable HTTP 実装（POST JSON-RPC、GET SSE、セッション、`Origin` 検証、Bearer 認証）。
- 標準ツールの実行ハンドラ（`search` / `get` / `query` / 編集トークンと `save`）。
- 動的 Interpreter ツールの一覧生成と実行（`provider_id` + `manifest_digest` のピン留め、`interpreter_mismatch` 時の再取得、`displays` の content 写像、`structuredContent`、`notifications/tools/list_changed`、`invocation_id` によるキャンセル）。
- `serve` の実体化、カタログ監視ループの起動、エンドツーエンドの認証・権限テスト。

A-4 では `agent` kind 外のユーザー資産への書き込みを、R2 相当の承認を伴う別経路として追加する。
