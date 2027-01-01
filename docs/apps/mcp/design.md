# Harmion MCP サーバーの設計

状態: 実装済み
対象: Harmion MCP サーバー（`apps/mcp`、A-3 / A-4）
最終更新: 2027-01-01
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

- `serve --read-only` を指定した起動、または保存済み資格情報の `write` grant が無い接続では、標準書き込み 3 ツール（`harmion_create` / `harmion_edit` / `harmion_delete`）を `tools/list` に露出せず、直接 `tools/call` してもアプリ側で `read_only`（`isError: true`）として拒否する。`harmion_get` / `harmion_get_many` と `harmion_query` は編集トークンを発行しない読取り専用 API を使い、`harmion_get` / `harmion_get_many` に明示的な `include_edit_token: true` を渡すと `read_only` エラーになる。

## 2. トランスポート（MCP Streamable HTTP）

単一エンドポイント `/mcp` を提供する（`apps/mcp/src/server.rs`）。`POST /mcp`、`GET /mcp`、`DELETE /mcp` 以外は 405、`/mcp` 以外のパスは 404 を返す。

### 認証・セキュリティ（fail-closed）

- **Bearer トークン認証（既定必須）**:
  - トークンの解決順は `--token <TOKEN>` → 環境変数 `HARMION_MCP_TOKEN` → 未指定時は起動時に 32 バイトの乱数（64 桁小文字 hex）を自動生成し、標準エラー（stderr）へ一度だけ表示する。標準出力は汚さず、ディスクへ保存しない。
  - すべての `/mcp` リクエストで `Authorization: Bearer <token>` を検証する。一致は SHA-256 ダイジェスト同士を `subtle` の定数時間比較で行う。ヘッダー欠落・スキーム不正・重複ヘッダー・不一致は `401 Unauthorized` と `WWW-Authenticate: Bearer` を返す。
  - 無認証モードは `--allow-unauthenticated` を明示した場合だけ許可する。非 loopback アドレス（`!addr.ip().is_loopback()`）への bind と併用した場合は起動時エラーで拒否する（資格情報の読み込みより前に検査する）。loopback 上でも無認証は起動時に警告を stderr へ出す。
- **`Origin` ヘッダー検証（ブラウザ CSRF / DNS リバインディング対策）**:
  - `Origin` ヘッダーが存在する場合は許可オリジン `http://localhost[:port]`、`http://127.0.0.1[:port]`、`http://[::1][:port]` のみ許可し、それ以外（`https`、別ホスト、`localhost.evil` 等の部分一致、`null`、重複ヘッダー、パス付き）は `403 Forbidden` で拒否する。
  - `Origin` ヘッダーが無い非ブラウザの CLI / エージェントクライアントは Bearer 認証を条件に許可する。認証の有無にかかわらず Origin 検査を先に行う。
- **ボディサイズ上限**: `POST /mcp` のボディは 4 MiB（`MAX_POST_BODY_BYTES`）を上限とする。`Content-Length` 超過とストリーム読み込み中の超過の双方を `413 Payload Too Large` で拒否する。
- **既定 bind**: `127.0.0.1:8787`（`serve --bind`）。`--bind` は `IP:port` を直接解釈し、必要ならホスト名を解決する。

### セッション管理（`Mcp-Session-Id`）

- `POST /mcp` の `initialize` が成功したとき、32 バイト乱数の 64 桁 hex をセッション ID として発行し、レスポンスヘッダー `Mcp-Session-Id` で返す。`initialize` は `id` を持つ JSON-RPC 要求でなければならない。
- セッション状態は最終利用時刻、進行中リクエストの `request_key` 集合、SSE 送信用の bounded チャネル（容量 64）、閉鎖通知を持つ。
- `initialize` 以外の `POST /mcp`、`GET /mcp`、`DELETE /mcp` は `Mcp-Session-Id` を必須とする。欠落・空・重複は `400 Bad Request`、未知の ID は `404 Not Found` を返す。有効なセッションを使うたびに最終利用時刻を更新する。
- セッション上限は 64。`initialize` 時に 30 分より古く進行中呼び出しの無いセッションを整理し、それでも上限に達する場合は最も古いセッションを閉じて解放する。整理対象のセッションに紐づく進行中呼び出しには `interpreter-cancel` を送る。
- `DELETE /mcp` はセッションを閉じ、SSE ストリームを終了させ、そのセッションに紐づく進行中呼び出しへ `interpreter-cancel` を送り、`204 No Content` を返す。

### SSE（`GET /mcp`）

- `Accept` に `text/event-stream` を含むことを必須とし、無い場合は `406 Not Acceptable` を返す。
- 有効なセッションの SSE ストリームを開き、最初に `: connected` のコメント、以後 15 秒ごとに `: keep-alive` のコメントを送る。
- ストリームは `Catalog` の `tokio::sync::watch` 変更通知（公開ツール一覧が実際に変化したときのみ）を購読し、`event: message\ndata: {"jsonrpc":"2.0","method":"notifications/tools/list_changed"}\n\n` を配信する。
- セッション閉鎖（`DELETE`・整理・サーバー停止）でストリームは終了する。サーバーは `Connection: close` を返す。

### POST の JSON-RPC メソッド

| メソッド | 動作 |
|---|---|
| `initialize` | `protocolVersion` をネゴシエートする。対応版は `2025-11-25` / `2025-06-18` / `2025-03-26`（新しい順、既定・最新は `2025-11-25`）。クライアントの要求が対応版ならその版を、未対応なら `2025-11-25` を返す。`capabilities: { "tools": { "listChanged": true } }`、`serverInfo: { "name": "harmion-mcp", "version": env!("CARGO_PKG_VERSION") }`。 |
| `notifications/initialized` | `202 Accepted`（空ボディ）。 |
| `ping` | `{}` を返す。 |
| `tools/list` | `McpService::list_tools()` を `{"tools":[...]}` で返す。 |
| `tools/call` | `params.name` と `params.arguments` を受け取る。`request_key` は必ずセッション単位で一意化した `format!("{session_id}:{jsonrpc_id}")` とする。`ToolCallOutcome::ProtocolError(e)` は `e.to_json_rpc(id)`、`ToolCallOutcome::Result(r)` は `r.to_mcp_json()` を JSON-RPC result として返す。 |
| `notifications/cancelled` | `params.requestId` から対応する `session_id` スコープの `request_key` を組み立てて `cancel_request` を呼び、`202 Accepted` を返す。 |
| 未知メソッド | `id` 付き要求は JSON-RPC `-32601 Method not found`。`id` の無い未知通知は応答せず `202 Accepted`。 |

- JSON パース失敗は `-32700 Parse error`、配列などのバッチ・オブジェクトでない値・`jsonrpc` 不正・`method` 不在・`id`/`params` の型不正は `-32600 Invalid Request` を HTTP 400 で返す。
- `ping` / `tools/list` / `tools/call` は `id` を持つ要求でなければならない（欠落は `-32600`）。`tools/call` のパラメータ不正は `-32602 Invalid params`。
- **切断キャンセル**: `tools/call` の処理中にクライアントの HTTP 接続が応答完了前に切断されると、呼び出し Future が drop され、`CallGuard` が進行中の `request_key` に対して `cancel_request` を非同期タスクで実行し、Harmion ノードへ `interpreter-cancel` を送る。`cancel_request` は対象の `invocation_id` を呼び出し表から取り除いてからキャンセルを送るため、呼び出し Future の drop で古いエントリが残らない。
- **グレースフル停止**: `serve` は `Ctrl+C` / `SIGTERM` で停止要求を受け、接続受付を止め、全セッションを閉じて SSE と進行中呼び出しを終了させ、接続を短い上限時間で drain する。`interpreter-watch` ループも停止時に中断される。

## 3. 露出ツール契約

### 標準ツール（`harmion_*` 予約）

標準ツール名は `harmion_*` を予約し、次の7つを固定とする。

| ツール | 種別 | 呼び出す App API |
|---|---|---|
| `harmion_search` | 読み取り | `search` / カーソル時 `search-next` |
| `harmion_get` | 読み取り | `get`（書込み可能な接続で既定は編集トークン発行。`include_edit_token:false` または読み取り専用接続では `get_read_only`） |
| `harmion_get_many` | 読み取り | ID ごとに `get` / `get_read_only`（最大4並列、最大32件） |
| `harmion_query` | 読み取り | `query` / `query-next`（読み取り専用接続では `query_read_only` / `query_next_read_only`） |
| `harmion_create` | 書き込み | `save` の Create |
| `harmion_edit` | 書き込み | 編集トークン取得後の `save` の Edit |
| `harmion_delete` | 書き込み | 編集トークン取得後の `save` の Delete |

書き込みツールは、`serve --read-only` でないことと保存済み資格情報の grant に書き込み権限があることの両方を満たす場合だけ露出・受理する。`--read-only` で接続した場合、または `write` grant が無い場合は `harmion_create` / `harmion_edit` / `harmion_delete` を露出しない。直接呼ばれた場合も `read_only` エラーで拒否する。書き込みは呼び出し直前に `get` で編集トークンを取り、`save` するのではなく、呼び出し引数の `edit_token`（`harmion_get` が返したもの）を使う。標準ツールは `outputSchema` を露出せず、`inputSchema` は `additionalProperties: false` で厳格に検証する。

標準7ツールの実引数:

- `harmion_search`: `text`（正規化 1〜1024 バイト、`cursor` 指定時は無視）、`fields`（省略時は本文のみ。要素は `{"type":"body"}` または `{"type":"attribute","namespace":"...","key":"..."}` の配列）、`condition`（下記の条件 JSON、省略可）、`limit`（1〜32、既定 10）、`cursor`（前回の `next` の 64 桁 hex）。`text` または `cursor` のいずれかが必要。応答は `{items,next,source,coverage,semantic}`。
- `harmion_get`: `content_id`（64 桁小文字 hex）、`include_edit_token`（任意の真偽値）。書き込み可能な接続では `include_edit_token` が未指定または `true` のとき `get` を呼び編集トークンを発行し、`false` のとき表示専用の `get_read_only` を呼ぶ。読み取り専用接続では常に `get_read_only` を呼び、`include_edit_token: true` は `read_only` エラーにする（編集トークンを発行しない）。応答は App API の表示用ビュー（`content`、`edit_token`、`created_at`、`updated_at`、`body_update_id`、`conflicts`、`deletion_conflict`）。
- `harmion_get_many`: `ids`（必須、1〜32件・重複なしの64桁小文字 hex 配列）、`include_edit_token`（任意、`harmion_get` と同じ）。各 ID を独立に取得し、入力順の `{items, truncated, omitted_ids}` を返す。item は成功なら `{content_id, view}`、失敗なら `{content_id, error:{code,message,details}}`。404/403/413 や 429/503 の容量系、個別タイムアウトは item エラーにして他の ID を続行し、バッチ自体は `isError: false` とする。認証失効（401/OAuth）、接続情報不正、ノード到達不能などはバッチ全体の `isError: true` とし、残りを打ち切る。同時実行は最大4、各 `view` JSON の合計は 8 MiB、全体期限は 60 秒。最初の1件はサイズ超過でも返し、次以降を足して上限を超えるか期限に達した場合は、その ID と残りを `omitted_ids` に入れて `truncated: true` を返す。未取得 ID の再試行は呼び出し側が行い、サーバーは 429/503 を自動再試行しない。ID ごとに独立した読み取りで単一スナップショットではない。
- `harmion_query`: `condition`（下記の条件 JSON、省略時は全てに一致）、`limit`（1〜32、既定 10）、`cursor`（前回の `next` の 64 桁 hex）。応答は `{items,next}`。読み取り専用接続では編集トークンを発行しない API を使う。
- `harmion_create`: `kinds`（必須、空でなく重複無しの文字列配列）、`content_id`（任意、64 桁 hex、省略時は乱数生成）、`request_id`（任意、64 桁 hex、省略時は乱数生成）、`body`（任意の文字列）、`attributes`（任意の配列。要素は `{"namespace":"...","key":"...","value":<任意 JSON>}`）。`kinds` はそのままノードへ渡し、サーバーは `agent` を暗黙に追加しない。
- `harmion_edit`: `content_id` と `edit_token`（必須）、`request_id`（任意）、`body`（任意、置換）、`attributes`（任意。要素は `value` を設定するか `absent: true` で解除する）、`kinds`（任意。`{"add":[...],"remove":[...]}`）。指定した変更だけを適用し、空の変更は拒否する。
- `harmion_delete`: `content_id`、`edit_token`（必須）、`request_id`（任意）。

条件 JSON（`condition`）の形式:

- `{"type":"and"|"or","conditions":[...]}`、`{"type":"not","condition":...}`
- `{"type":"kind","kind":"..."}`
- `{"type":"last_edited_at","operator":"less"|"less_or_equal"|"greater"|"greater_or_equal","utc_micros":<int>}`
- `{"type":"attribute","namespace":"...","key":"...","predicate":...}`。predicate は `{"type":"exists"}`、`{"type":"eq","value":...}`、`{"type":"compare","operator":...,"value":<string|number>}`、`{"type":"contains","value":...}`、`{"type":"contains_any"|"contains_all","values":[...]}`。
- `{"type":"conflicted"}`。

### `_meta`・エラー JSON 形式

- `tools/call` の成功結果は `{"content":[...],"isError":false}` を持ち、`structuredContent` は結果の JSON が object のときだけ付ける。`_meta` は Interpreter 呼び出しで `invocation_id`、`provider_id`、`manifest_digest`、`interpreter`（呼び出し要求のピン留め値）、応答由来の `partial`（true のときのみ）と `watermark`（あるときのみ）を持つ。
- ツール実行エラーは `isError: true` とし、`content[0]` は `{"code":"...","message":"...","details":{...}}` の JSON テキスト（object でない場合は pretty JSON）にする。`structuredContent` は付けない。ノードの HTTP ステータス・App API エラーコード・サーバーメッセージは `details` に保持し、長いテキストは 2048 文字で切り詰める。
- `harmion_get_many` の item エラーはバッチ全体の `isError` を立てず、成功結果の `items[]` に `{"content_id":"...","error":{"code":"...","message":"...","details":{...}}}` として入れる。エラー構造は単体 `harmion_get` と同じ写像を使い、403 は読み取り文脈（`Read<Filter>`）のメッセージにする。
- 未知ツールや引数が JSON object でない場合などはツール結果ではなく JSON-RPC エラー（`-32602` 等）にする。
- **403 の文脈分離**: `Write<Filter>` による書き込み拒否（`harmion_create` / `harmion_edit` / `harmion_delete`）は `write denied` として `agent` kind と書き込み grant の説明を出す。読み取りの 403 は `Read<Filter>`、Interpreter 呼び出しの 403 は `call_patterns` とプロバイダ可用性を説明し、`agent` が必要だと誤誘導する文言を出さない。

### 動的 Interpreter ツール

- `interpreter-list` で見える `status == approved` の登録だけを露出する。`pending` / `revoked` / `superseded` / `unregistered` は露出しない。
- ツール名は `interp_<変換名>` とする。変換は決定的で、Interpreter 名の `/` を `__` に置き換える（例: `wiki/links` → `interp_wiki__links`、`wiki/graph/2hop` → `interp_wiki__graph__2hop`）。MCP ツール名の制約（`[A-Za-z0-9_.-]`、1〜128 文字）を満たさない名前は露出しない。
- 変換結果が衝突する場合、128 文字を超える場合、`harmion_*` 予約名に当たる場合は fail-closed とする。衝突した全該当エントリを除外し、警告ログを出し、除外情報（元の名前・衝突したツール名・理由）をカタログに保持する。除外は入力順に依存せず決定的であり、`harmion_*` と衝突する動的ツールは絶対に露出しない。
- `input_schema` は manifest の `input_schema` をそのまま MCP の `inputSchema` に使う。`title` / `description` / `examples` も manifest から写す。`outputSchema` は当面露出しない（ノードは `output_schema` の JSON Schema 検証を行っておらず、`data` が object でない場合にクライアント側の検証エラーを招くため）。
- 呼び出しはカタログが保持する `provider_id` と `manifest_digest` の両方を必ずピン留めして `interpreter-call` に渡す。409 `interpreter_mismatch` を受けたら `interpreter-describe` を再取得してカタログを更新し（[カタログ同期](#5-カタログ同期の設計) の `refresh_provider`）、その呼び出しはエラーとして返す。自動再実行はしない。
- 応答の `displays[]` を MCP の `content[]` へ写像する。`text/plain` / `text/markdown` はテキスト content、`image/png` / `image/jpeg` / `image/webp`（base64）は任意の `alt` を先頭のテキスト content にしたうえで対応する `mimeType` の image content にする。`data` が JSON object のときは `structuredContent` にも併記する。`displays` が空のとき、または `data` が object でないときは `data` を JSON テキストとして `content[]` にも返す。`partial` と `watermark` は `_meta` に入れる。
- `interpreter-watch` をバックグラウンドで long-poll し、`watch_epoch` / `sequence` を追跡する。`reset_required: true` または `changed: true` で再同期し、公開ツール一覧（名前・digest・説明・スキーマ・接続状態）が実際に変化したときだけ MCP の `notifications/tools/list_changed` を配信する。
- 呼び出し元が採番した 32 バイト hex の `invocation_id` を `interpreter-call` に渡す。MCP のキャンセル（`notifications/cancelled` または HTTP 切断）を受けたら同じ `invocation_id` で `interpreter-cancel` を送る。長時間の `watch` / `call` が `cancel` や他の呼び出しをブロックしないよう、リクエストごとに独立した `Client` を使う。

## 4. 資格情報と接続

- 資格情報は `<state_dir>/mcp-credentials.json` に保存する。ディレクトリは所有者限定（0700）、ファイルは `ProtectedDir` により 0600 で原子的に置き換える。トークンはログ・`status`・エラーに出力しない。`wiki-server` の `credentials.json` とはファイル名を分離しており、同じ `--node` ディレクトリを共有しても衝突しない。
- `--state-dir` を省略した場合は `--node` と同じディレクトリを使う。`--node` は `connection.json` を持つ Harmion ノードのディレクトリである。
- refresh token は使用ごとに回転する。サーバー全体で `RefreshGate::shared()` の単一フライトを使い、`mcp-credentials.lock` でプロセス間の回転を直列化する。ロックの取得・再読込・採用・refresh・原子的 save は `CredentialSource` の契約として SDK 側のゲートが一括で行い、`FileCredentialSource::save` は保持中の `client_id` と消費した refresh token が一致するときだけ書き込む。リクエストごとに `FileCredentialSource` から最新の資格情報を読み込んだ独立 `Client` を作る。
- 送信前の接続失敗（UDS 接続拒否など）は一時エラーのまま再試行でき、送信後の応答喪失・タイムアウトや refresh 成功後の save 失敗では `mcp-credentials.reauth` の durable マーカーを記録して fail-closed にする。マーカーがある間は旧 refresh token を再提示せず `harmion-mcp connect` を要求する。
- 本番アダプタ（`apps/mcp/src/adapters.rs`）は `ClientFactory` を保持し、`HarmionDataApi` と `InterpreterApi` の各メソッド呼び出しごとに独立した `Client` を生成する。長時間の `watch` / `call` は他の呼び出しや `cancel` をブロックしない。
- `connect` は `Client::anonymous` → `connect-start`（v3 offer）→ `connect-status` ポーリング → `connect-complete` → `token_exchange` の順に進む。旧資格情報が存在し `client_id` が異なる場合は、新資格情報を保存する前に旧資格情報で `revoke_self` を呼ぶ（D-46）。失敗しても新接続は成立させ、警告を出す。ctrl-c とタイムアウトでは保留中の要求を `connect-cancel` で取り下げる。
- `status` は保存済み資格情報（トークンなし）、接続先、可視 Interpreter ツール一覧（MCP ツール名・元の名前・`connected`・`manifest_digest`）と除外情報を表示する。
- `serve` は `--node`（必須）、`--state-dir`（省略時は `--node`）、`--bind`（既定 `127.0.0.1:8787`）、`--token`（`HARMION_MCP_TOKEN` 対応）、`--allow-unauthenticated`（既定 false、loopback 限定）、`--read-only`（既定 false、標準書き込み 3 ツールを非露出・実行拒否）を受け付ける。起動手順は、bind と無認証の安全性検査、`connection.json` と資格情報の検証、`ClientFactory` 構築、Bearer トークン解決（自動生成時は stderr 表示）、`Catalog` 初期同期、`interpreter-watch` ループ起動、Streamable HTTP サーバー起動、`Ctrl+C` / `SIGTERM` によるグレースフル停止の順である。

## 5. カタログ同期の設計

- `CatalogSnapshot` は `watch_epoch`、`sequence`、`tools: BTreeMap<tool_name, CatalogEntry>`、除外リスト（`excluded`）を保持する。`CatalogEntry` は `provider_id`、元の `name`、`title`、`description`、`reads`、`input_schema`、`examples`、`manifest_digest`、`connected`、`max_concurrency` を持つ。
- 取得は `interpreter-list` を呼び、`status == approved` の項目だけを対象にする。既存カタログの項目と `(provider_id, manifest_digest)` が一致する場合は `interpreter-describe` を省略し、`input_schema` と `examples` を再利用する。新規または digest が変化した項目だけ `interpreter-describe` を呼ぶ。`connected` 等の一覧側の値を最新として反映する。
- 一覧後の `interpreter-describe` が別の `provider_id` / `manifest_digest` を返した場合は、別世代のスキーマを混ぜないよう同期をエラーにする（次の同期でやり直す）。`describe` が `approved` 以外になっていた場合はその項目を公開しない。
- `refresh_provider(provider_id)` は 409 `interpreter_mismatch` 後の単体再取得用に、その `provider_id` だけを `interpreter-describe` で取り直し、カタログの該当項目を更新・削除する。`interpreter-list` は呼ばない。
- 変更通知は `tokio::sync::watch` で購読者へ配信する。`watch_epoch` / `sequence` の更新や同等のツール一覧の再取得では通知せず、公開ツール一覧（`tools` の内容）が変化したときだけ通知する。
- バックグラウンド監視ループは現在の `watch_epoch` / `sequence` で `interpreter-watch` を long-poll する（`wait_ms` は最大 20,000）。`reset_required: true` または `changed: true` で再同期し、エラーは 250ms から 30 秒の指数バックオフで再試行する。ウォッチ解除・終了はタスクの中断で行う。
- テスト容易性のため、ノード呼び出しは `InterpreterApi` トレイト（`list` / `describe` / `watch` / `call` / `cancel`）で抽象化する。実装は `ClientFactory` ベースの本番アダプタとテスト用モックを提供する。

## 6. A-3 の実装範囲と残り

A-3 Step 1 で実装済み:

- この設計文書の正本化とドキュメント登録。
- `apps/mcp` クレート骨格、`auth` / `connect` / `naming` / `catalog`、`connect` / `status` CLI。
- 命名・接続 offer・資格情報・カタログ同期・watch 通知・単体再取得の回帰テスト。

A-3 Step 2a で実装済み:

- 当時の標準6ツール（`harmion_search` / `harmion_get` / `harmion_query` / `harmion_create` / `harmion_edit` / `harmion_delete`）と動的 Interpreter ツールの実行ハンドラ。
- 読み取り専用モードでの書き込みツール非露出・実行拒否、編集トークンの読み取り専用/書込み可能な接続での扱い。
- `displays[]` の content 写像、`structuredContent`、`_meta`、エラー JSON、403 の文脈分離、`interpreter_mismatch` 時の再取得、`invocation_id` によるキャンセル。
- `ToolCallOutcome` による JSON-RPC エラーとツール結果の分離、`McpService` の呼び出し表。

A-3 Step 2b で実装済み:

- `/mcp` の Streamable HTTP 実装（`POST` / `GET` / `DELETE`、JSON-RPC メソッド、セッション、SSE、`Origin` 検証、Bearer 認証、ボディ上限、`413`/`401`/`403`/`404`/`400` の fail-closed 応答）。
- `client_factory` ベースの本番アダプタ、`serve` の実体化、`interpreter-watch` ループ起動、`Ctrl+C` / `SIGTERM` グレースフル停止。
- HTTP / セキュリティ結合テストと、一時ローカル Harmion ノードを使った E2E テスト（標準ツール、`agent` kind 境界、動的 Interpreter 露出と SSE 通知、`notifications/cancelled` と切断・`DELETE` のキャンセル伝播、`--read-only`、トークン自動生成・環境変数・無認証 loopback）。
- ドキュメント同期（この設計文書、roadmap、記録）。

A-3 Step 3 で実装済み（配布）:

- Nix パッケージ `harmion-mcp`（`flake.nix` の `packages` と `default` 環境）。`Cargo.nix` / `crate-hashes.json` は crate2nix で再生成済み。
- systemd user service [deploy/systemd/harmion-mcp@.service](../../../deploy/systemd/harmion-mcp@.service)。`EnvironmentFile` で 0600 のトークンファイルを必須にし、既定 bind `127.0.0.1:8787`、Bearer 認証必須のまま起動する。運用手順は [Linux user service](../../ops/linux-service.md#mcp-serverharmion-mcp)。
- `harmion-mcp` のサードパーティライセンス通知（`scripts/generate-third-party-notices.sh` と `licenses/harmion-mcp/THIRD-PARTY-NOTICES.txt`）を同梱。
- `harmion-update` のバイナリ symlink、`--systemd` の unit 配置、`--restart` の対象（active / enabled な `harmion-mcp@<instance>.service` インスタンスのみ。未設定ホストではスキップ）に追加。

追加実装（2027-01-01）:

- 標準読み取りツール `harmion_get_many` の追加（最大32件、最大4並列、8 MiB ビュー予算、60秒期限、item 単位の部分失敗と `omitted_ids`）。

A-3 は完了。残りは A-4 で、`agent` kind 外のユーザー資産への書き込みを、R2 相当の承認を伴う別経路として追加する。
