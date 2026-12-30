# Interpreter v2 契約

状態: 設計（実装済み v2.3）
対象: Harmion ノード内の Interpreter 登録・発見・呼び出し仲介・Provider 接続・認可（v2）
最終更新: 2026-12-30
正となる実装: [crates/node/src/interpreter](../crates/node/src/interpreter)、[crates/net-native/src/interpreter](../crates/net-native/src/interpreter)、[crates/protocol/src/interpreter.rs](../crates/protocol/src/interpreter.rs)、[apps/wiki-server/src/provider.rs](../apps/wiki-server/src/provider.rs)
参照: `docs/core/requirements.md`、`docs/core/app-api.md`、`docs/core/node-management.md`、`docs/core/owner-auth.md`、`contracts/interpreter-v1.md`

この文書は、Harmion ノード内で Interpreter の登録・発見・呼び出しを仲介する v2 契約を定める。
v1 の「呼び出し元が編集トークン付き Content スナップショットを押し込む方式」を廃止し、**Capability 委譲・読み取り専用・階層名前空間**を軸に再構成する。

## 1. 位置づけと基本原則

Harmion のアプリ特性（Surface 性・Write 性・Interpret 性）のうち、Interpreter は **Interpret 性（既存コンテンツを他アプリやエージェントが再利用できる形へ解釈・投影する責務）** に特化する。

1. **Write 性の排除（Harmion に対する読み取り専用契約）**:
   * Interpreter API 自体は Harmion への書き込み操作を提供しない。
   * Provider は Interpreter 呼び出しの副作用として Harmion の Content を書き換えない（登録元アプリの資格情報に `Write<Filter>` がある場合でも、Interpreter 処理からは書き込まない契約とする）。保存や提案の永続化が必要な場合は、呼び出し元（または別ワークロード）が自身の `Write<Filter>` 権限で実行する。
   * **非強制性の明記**: `reads` と同様、Provider が登録元アプリの `Write<Filter>` 資格情報を共有する場合、ノードは Interpreter 処理中の書き込みを技術的に識別・禁止できない。本項は Provider および登録元アプリへの行動規範であり、ノードによる技術的保証ではない。

2. **Capability 委譲型**:
   * 呼び出し元は対象 Content や編集トークンを押し込まず、計算パラメータ（`input` JSON）だけを渡す。
   * Provider 自身が通常の App API（`Read<Filter>` および `Query` / `Search` / `Subscribe`）で対象コーパスを読み取り、必要に応じて増分インデックスを保持する。

3. **再試行可能性・外部 I/O の境界・キャッシュの切り分け**:
   * **Harmion 状態に対する再試行可能性**: 通信断やタイムアウト後の再試行で重複実行されても、Harmion のデータ状態を壊さないこと。また、現在時刻に依存しないことを原則とし、相対日付（今日・過去 7 日など）は呼び出し元（Folio や MCP 等）が絶対日付・時刻範囲へ展開して `input` に渡す。
   * **外部 I/O・非決定性（LLM 等）の境界**: ノードは Provider 内部の外部ネットワーク通信・課金・出力の揺らぎを技術的に禁止・検知できない。外部送信・課金・非決定性を伴う Provider はその旨を manifest の `description` に明示し、再試行時の二重課金防止等は Provider 側のメモ化等で吸収する責任を持つ。
   * **キャッシュの扱い**: Harmion ノード本体は結果キャッシュおよび鮮度保証を持たない。クライアント側（`harmion-client` 等）が行うキャッシュは、TTL や明示的な更新契機（保存確定・一覧更新など）に基づく **best-effort** とする。

4. **ノードは仲介に徹する**:
   * 計算の実装、結果キャッシュの保持、未起動 Provider の自動起動、遠隔ノード上の Provider 実行はノードの責務外とする。ノード内へ動的ライブラリとしてロードせず、別プロセス・別アプリ（`wiki-server` や `systemw` 等）が Provider WS で接続する。

## 2. 名前空間と認可モデル

### 2.1 階層名前空間

Interpreter 名は実行基盤（`systemw/...` 等）ではなく、**意味・ドメイン単位の階層名**を用いる。

* 構文: `<segment>(/<segment>)+`（最低 2 階層、全体 1〜128 バイトの ASCII）
* `<segment>`: `[a-z0-9][a-z0-9._-]*`（先頭・末尾の `/`、`//`、`.`、`..`、`*` は禁止）
* 例: `wiki/backlinks`、`wiki/2hop`、`mote/threads`、`ledger/balance`

名前を実行基盤から切り離すことで、実装を `wiki-server` から `systemw` へ移行しても呼び出し元（Folio・HTTP MCP Server 等）の契約を壊さない。

### 2.2 対称な全称パターン認可（`Provide` / `Call`）

アプリの grant に以下のパターン集合を持つ。v1 の boolean 一括 `call` と `provide` / `provide_names` は廃止し、両者を同一のパターン文法へ統一する。

| grant フィールド | 型 | 意味 |
| ----- | ----- | ----- |
| `provide_patterns` | `string[]` | このアプリが Provider として登録・提供できる名前パターン集合（空は提供不可） |
| `call_patterns` | `string[]` | このアプリが呼び出せる Interpreter の名前パターン集合（空は呼び出し不可） |

パターン文法（各 1〜128 バイト、1 アプリあたり最大 64 件）:

* **個別指定**: `ledger/balance`（完全一致のみ）
* **名前空間全称**: `wiki/*`（`wiki/` 配下の全名前。多段 `wiki/graph/2hop` を含む）
* **全体全称**: `*`（全名前空間。`systemw` のような汎用ランタイム向け）

`provide_patterns`・`call_patterns` はいずれも `Read` / `Write` を含意しない。管理権限（`manage_apps` / `manage_nodes`）はアプリ grant に存在せず、管理操作はすべて所有者専用の管理プレーン（UDS / SSH stdio、Android は in-process JNI）で行う。

### 2.3 `reads` 宣言の意味と `Read<Filter>`・`Call` の信頼境界

* **`reads` の意味**: manifest の `reads` は、ノードが技術的に隔離・強制するサンドボックス境界ではなく、「この Provider が参照すると申告し、所有者へ開示する kind」である。所有者が信頼する単位は個別 Provider の隔離ではなく、原則として登録元アプリである。
* **ノードによる検査**: ノードは `interpreter-register`・`interpreter.attach`・`interpreter-approve` 時に、**申告された `reads` が登録元アプリの現行 `Read<Filter>` の部分集合であること**を検証する（不足していれば 403 `forbidden` で拒否）。ただし、同一アプリ資格情報を使って Provider が `Read<Filter>` 内の別 kind を読むことや、出力にそれを含めること自体はノードから防げない。
* **複数 kind Content の可視性**: Harmion の `Read<Filter>` は Content 単位の権限である（`requirements.md` §6.2）。複数 kind（例: `wiki` と `ledger`）を持つ Content は、`reads: ["wiki"]` の Provider からも Content 全体（他 kind の属性を含む）が閲覧可能である。
* **`Call<Pattern>` の委譲範囲**: `Call<Pattern>` の許可は、「そのパターンに一致する承認済み Provider（将来追加・更新されるものを含む）が、自身の登録元アプリの `Read<Filter>` の範囲から算出して返す出力を受け取る許可」を意味する。呼び出し元自身が対象 kind の `Read<Filter>` を持つことは要求しない。「生データを読ませず集計ビューだけ公開する」運用は、ノードによる技術的強制ではなく、登録元アプリ（および `systemw` 等のランタイム隔離）を信頼した場合に成立する性質である。

### 2.4 登録状態・動的登録・`revoked` tombstone・OAuth 非失効（C 案）

Provider 登録は以下の 5 状態をとる。

| 状態 | 意味 |
| ----- | ----- |
| `pending` | 所有者の R2 承認待ち（他アプリ占有名または `revoked` tombstone 名への登録） |
| `approved` | 承認済み。WS へ attach して呼び出しを受理可能（同一 `name` でノード内高々 1 件） |
| `superseded` | 同名の別登録の承認、grant 縮小、またはアプリ失効・`revoke-self` により置き換え・失効した履歴 |
| `unregistered` | 登録元アプリ自身の `interpreter-unregister` により解除された履歴 |
| `revoked` | 所有者の R2 `interpreter-revoke` により停止された履歴（名前の tombstone として機能） |

管理プレーンの R2 は完全非対話を許さない（D-67）。初回接続時に所有者が R2 で `provide_patterns` を承認した後の動的運用を成立させるため、次の規則を定める。

1. **OAuth family 非失効**: `interpreter-register`（新規登録・manifest 更新）・`interpreter-unregister` によって既存アプリの OAuth access/refresh token family を失効させない。
2. **未占有名・自己所有名の即時反映**: 登録する `name` がアプリの `provide_patterns` に一致し、かつ次のいずれかを満たす場合、追加の所有者 R2 承認なしで即時 `approved` となる。
   * その `name` に `approved` 登録も、有効な `revoked` tombstone も存在しない（未占有の新規登録。`unregistered` / `superseded` 履歴のみの場合は未占有とみなす）。
   * 同一アプリがすでにその `name` の `approved` 登録を所有している（自己更新）。
3. **他アプリ占有名の置換は管理プレーン R2 必須**: すでに別アプリが `approved` で占有している `name` へ登録した場合は `pending` として作成され、既存の `approved` 登録を上書きしない。所有者が管理プレーンの `interpreter-approve`（R2、SSH 署名必須、`replace: true` および `expected_manifest_digest` 明示）で承認したときだけ、既存登録を `superseded` にし新登録を `approved` にする。
4. **`revoked` tombstone（自動復活の防止）**: 所有者が管理プレーンの `interpreter-revoke`（R2）で停止した `name` には tombstone が立つ。tombstone は同名に `approved` 登録が存在する間は有効でなく、古い `revoked` 行が残っていても `tombstone` は `false` になる。tombstone が有効なあいだは、同一アプリ・別アプリを問わずその `name` への `interpreter-register` は自動承認されず **必ず `pending`** となる。所有者が管理プレーンの `interpreter-approve`（R2、`expected_manifest_digest` 明示）で再承認した時点で tombstone が解除され、`approved` になる。
5. **`provider_id` の再利用規則**: 同一アプリが自身の `approved` または `pending` 登録を更新する場合のみ、同じ `provider_id` を維持する。`unregistered` / `superseded` / `revoked` になった登録の `provider_id` は再利用せず、再登録時は新しい `provider_id` を採番する。また `superseded` / `unregistered` / `revoked` は TUI の承認受信箱に出さず、直接承認もできない。

### 2.5 操作ごとの主体・権限・可視性

| 操作 | 経路 | 主体・必要権限 | 可視性・制約 |
| ----- | ----- | ----- | ----- |
| `interpreter-list` | App API (UDS) | 認証済みアプリ | `call_patterns` に一致する `approved` 登録 ＋ 自身の登録（全状態）のみ返す |
| `interpreter-describe` | App API (UDS) | 認証済みアプリ | `list` と同じ可視範囲のみ返す。不可視は 404 |
| `interpreter-watch` | App API (UDS) | 認証済みアプリ | `list` と同じ可視範囲の登録・更新・接続状態変化のみ通知 |
| `interpreter-register` | App API (UDS) | `provide_patterns` 一致 ＋ `reads ⊆ Read<Filter>` | 未占有・自己更新は即時 `approved`、他アプリ占有中または `revoked` tombstone ありは `pending` |
| `interpreter-unregister` | App API (UDS) | 登録元アプリ自身 | 自身の `approved` / `pending` 登録のみ `unregistered` へ遷移 |
| `interpreter-call` | App API (UDS) | `call_patterns` 一致 | 許可パターンの `approved` 登録のみ呼出可 |
| `interpreter-cancel` | App API (UDS) | 呼び出し開始アプリ自身 | 他アプリの `invocation_id` は 403 |
| `interpreter-list` / `describe` | 管理プレーン | 所有者（R0） | 全アプリ・全状態の登録（tombstone 状態含む）を返す |
| `interpreter-approve` | 管理プレーン | 所有者（R2・SSH 署名） | `pending` のみ対象。`expected_manifest_digest` 必須、置換時は `replace: true` 必須。tombstone 解除も兼ねる |
| `interpreter-revoke` | 管理プレーン | 所有者（R2・SSH 署名） | 任意の `approved` / `pending` 登録を `revoked` にし、名前の tombstone を立てて即時 detach |
| `change-grants` / `connect-approve` | 管理プレーン | 所有者（R2・SSH 署名） | `provide_patterns` / `call_patterns` の付与・縮小・失効 |

### 2.6 grant 縮小・失効・アプリ再接続時の挙動

* **`provide_patterns` 縮小・削除**: 新しいパターンに一致しなくなった登録は同一 DB transaction で `superseded` に遷移し、確立済み WS 上の該当 `provider_id` へ `interpreter.detached`（`reason: "grant_narrowed"`, `draining: false`）を送って即時切り離し、進行中呼び出しを 503 で終了する。
* **`Read<Filter>` 縮小**: 登録済み manifest の `reads` が新しい `Read<Filter>` を満たさなくなった場合も同様に `superseded` 遷移・即時 `detached` する。Provider 側は Subscribe 切断または 401/403 を検知した際、該当 kind のローカル索引を破棄する契約とする。
* **`call_patterns` 縮小・削除**: 許可外になった対象への実行中呼び出しをキャンセル（403 または 409）し、新規呼び出しを 403 で拒否する。
* **アプリ失効 / `revoke-self`**: そのアプリのアクティブな全登録（`approved` / `pending`）を明確に **`superseded`** へ遷移させる（tombstone は立てない）。WS 接続と進行中呼び出しは即座に終了し、再接続後に再登録する場合は新しい `provider_id` が採番される。アプリが再接続する際は、新資格情報の保存前に旧資格情報で `revoke-self` を呼び古い登録を残さない運用を推奨する。

### 2.7 `systemw`（`ext-harmion`）との責任分界

`systemw` は 1 ノードにつき 1 つの Harmion アプリ資格情報（例: `Read<all>`, `Provide<*>` 等）を共有し、その上で複数 WASM インスタンスをホストする。

* **Harmion ノードの責務**: アプリ資格情報単位の `provide_patterns`・`Read<Filter>` 検査、名前の一意性・占有衝突および `revoked` tombstone の保護（R2 承認）、呼び出し元の `call_patterns` 検査。
* **`systemw` 側の責務**: 各インスタンスの `[ext.harmion]` 設定に基づく kind 単位の Read/Subscribe 絞り込み、Wasmtime サンドボックス（メモリ・時間・HTTP allowlist 制限）の強制、`instance apply` 時の capability 承認。

### 2.8 最小監査ログ

ノード DB の監査表へ、R2 承認（`owner_audit`）とは別に、Interpreter 呼び出しの最小メタデータ（時刻、呼び出し元 `app_id`、対象 `provider_id` / `name`、`owner_app_id`、`manifest_digest`、`invocation_id`、結果ステータス・所要時間）を記録できる構造とする。`input`・`data`・`displays` の本文やトークンは一切記録しない。

## 3. Manifest（LSP・Folio・MCP 共通仕様）

manifest は、Folio エディタ（`wiki-lsp` の補完・Hover・Signature Help）、HTTP MCP Server の動的ツール定義生成、管理 TUI の承認確認画面の単一情報源となる。

```json
{
  "contract_version": 2,
  "name": "wiki/2hop",
  "title": "2-hop Related Pages",
  "description": "指定したページから 1〜2 hop で繋がる関連ページを共通リンク数順で返す",
  "reads": ["wiki"],
  "input_schema": {
    "type": "object",
    "properties": {
      "content_id": { "type": "string", "description": "起点ページの Content ID (hex32)" },
      "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
    },
    "required": ["content_id"],
    "additionalProperties": false
  },
  "output_schema": {
    "type": "object",
    "properties": {
      "pages": { "type": "array" }
    },
    "required": ["pages"]
  },
  "examples": [
    {
      "summary": "ページの関連一覧を取得",
      "input": { "content_id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef" }
    }
  ],
  "max_concurrency": 8,
  "runtime": {
    "kind": "external_process",
    "instance_id": null
  }
}
```

### フィールド制約と `manifest_digest`

* `contract_version`: `2` 固定。
* `name`: §2.1 の階層名前空間。
* `title`: 1〜128 バイトの UTF-8（制御文字と Unicode bidi 制御文字は不可）。
* `description`: 1〜2048 バイトの UTF-8（制御文字と Unicode bidi 制御文字は不可）。LSP Hover や MCP のツール説明にそのまま使用する。外部通信・LLM 利用・課金・非決定性がある場合はここに明記する。
* `reads`: 重複なしの kind 名配列（0〜64 個。入力のみで Harmion データを読まない計算は空配列 `[]` を許容）または `["*"]`。各 kind 名は制御文字と Unicode bidi 制御文字を含まない。§2.3 のとおり申告値であり、アプリの `Read<Filter>` の部分集合であることをノードが検査する。
* `input_schema` / `output_schema`: JSON Schema object（各符号化後 64 KiB 以下）。ノードは JSON object であることと上限のみ検査し、スキーマの解釈・バリデーションはクライアント／Provider 側の責務とする。
* `examples`: 省略可（最大 8 件）。各要素は `summary`（1〜256 バイト、制御文字と Unicode bidi 制御文字は不可）と `input`（JSON）。
* **表示テキストの安全検査**: ノードは制御文字（C0/C1）と Unicode bidi 制御文字（U+061C、U+200E/U+200F、U+202A〜U+202E、U+2066〜U+2069、U+2028/U+2029）を、manifest の `title`・`description`・`examples[].summary`・`reads` の kind 名、grant の `read`/`write` filter の kind 名、RPC の `method` 名に含めて拒否する。TUI/CLI/Android の表示は、保存済みの旧値も含めて改めて無害化する。
* `max_concurrency`: 省略可（1〜32、既定 8）。ノードはこの値を超えて同一 `provider_id` へ並行 `invoke` しない。
* `default_timeout_ms` は設けない。タイムアウトは呼び出しごとの `timeout_ms`（§4.3）で指定し、manifest に既定値を持たせない。
* `runtime`: 省略可の識別・デバッグ用メタデータ（`kind`: `"external_process" | "systemw_wasm"`、`instance_id`: 任意文字列 1〜128 バイト）。アプリによる自己申告であり、ノードは検証しない。セキュリティ保証と誤認されやすい隔離フラグ（`network_isolated` 等）は設けない。
* manifest 全体は 160 KiB 以下。未知フィールドは拒否する。
* **`manifest_digest` の算出**: 検証済み manifest を正規化 JSON（全オブジェクトのキーを **UTF-8 バイト昇順**＝ Rust の `BTreeMap<String, Value>` 標準順に統一・空白なし、省略可能フィールドは既定値展開せず入力の有無を保持）へ符号化し、その SHA-256（64 桁小文字 hex）を算出して登録・一覧・呼び出し結果に付与する。

## 4. トランスポートと App API

ローカル App API は **HTTP over UDS**（`POST /app/v1/{operation}`、Android SDK データプレーンのみ暫定 pinned loopback HTTPS）。認証は `Authorization: Bearer <access_token>`。

### 4.1 登録・更新・解除

#### `POST /app/v1/interpreter-register`

* 本文: §3 の manifest JSON。
* 応答（HTTP 200）:
  ```json
  {
    "provider_id": "hex32",
    "name": "wiki/2hop",
    "contract_version": 2,
    "manifest_digest": "hex32",
    "status": "approved"
  }
  ```
* 同一アプリが自身の `approved` または `pending` 登録を更新した場合は同じ `provider_id` を維持し、manifest と `manifest_digest` を更新する。
* `manifest_digest` が変化した更新では、ノードは旧 `manifest_digest` で attach 済みのセッションへの新規ルーティングを即座に止め、進行中呼び出しの drain 後に `interpreter.detached`（`reason: "manifest_updated"`, `draining: true`）を送る。Provider が新しい `manifest_digest` で再 `attach` するまで新 digest 宛の呼び出しは 503 となる。
* 1 アプリあたりのアクティブ登録（`approved` ＋ `pending`）は最大 64 件、ノード全体で最大 256 件とする（超過は 429 `interpreter_capacity`）。
* エラー: `provide_patterns` 不一致または `reads` が `Read<Filter>` を超える場合は 403 `forbidden`、形式不正は 400 `invalid_request`。

#### `POST /app/v1/interpreter-unregister`

* 本文: `{"provider_id": "hex32"}`
* 応答（HTTP 200）: `{"unregistered": true, "provider_id": "hex32"}`
* 登録元アプリのみ実行可能（他アプリは 403、未知・既に解除済みは 404）。実行中の WS attach があれば即座に `interpreter.detached`（`reason: "unregistered"`, `draining: false`）で解除し、進行中呼び出しを 503 で終了する。

### 4.2 発見・購読

#### `POST /app/v1/interpreter-list`

* 本文なし。可視範囲（§2.5）の一覧と、`interpreter-watch` の基準となる `watch_epoch`・`sequence` を**同一時点のスナップショット**として返す。
  ```json
  {
    "watch_epoch": "hex32",
    "sequence": "42",
    "providers": [
      {
        "provider_id": "hex32",
        "owner_app_id": "hex32",
        "owner_app_name": "wiki-server",
        "name": "wiki/2hop",
        "contract_version": 2,
        "title": "2-hop Related Pages",
        "description": "...",
        "reads": ["wiki"],
        "manifest_digest": "hex32",
        "status": "approved",
        "connected": true,
        "max_concurrency": 8
      }
    ]
  }
  ```
* `watch_epoch` はノード起動ごとに生成されるランダムな 32 バイト hex、`sequence` は起動内で単調増加する 10 進文字列。
* `owner_app_name` は OAuth クライアントを持たないアプリでは `null` を許容する（`Option<String>`）。表示側は `null` の場合に `app_id` の短縮表示へフォールバックする。

#### `POST /app/v1/interpreter-describe`

* 本文: `{"provider_id": "hex32"}` または `{"name": "wiki/2hop"}`（`name` 指定時は現在 `approved` な 1 件を返す）。
* 応答: `list` の項目（`owner_app_id` / `owner_app_name` を含む）に加え、`input_schema`、`output_schema`、`examples`、`runtime`、`approved_at` を返す。

#### `POST /app/v1/interpreter-watch`

* ポーリング依存を避け、HTTP MCP Server の `notifications/tools/list_changed` や Folio の補完候補更新を駆動するための変更通知エンドポイント。
* 本文: `{"watch_epoch": "hex32", "since_sequence": "42", "wait_ms": 20000}`（`wait_ms` は 0〜20,000、省略時 20,000）。
* **可視範囲フィルタと取りこぼし防止**:
  * ノードは変更イベント発生時に、その変更が **呼び出し元アプリの可視範囲（§2.5）に影響するか**（対象 Provider の登録・更新・承認・解除・接続/切断、または呼び出し元自身の `call_patterns` 変更）を判定する。不可視 Provider の活動だけでは `changed: true` を返さず、サイドチャネル漏洩を防ぐ。
  * `list` で取得した `sequence` をそのまま `since_sequence` へ渡せば、`list` と `watch` の間に起きた可視範囲の変更も取りこぼさず即座に `changed: true` で返る。
* 応答:
  * `watch_epoch` が現在のノード起動世代と一致しない場合（ノード再起動後など）は、待たずに `{"reset_required": true, "watch_epoch": "new_hex32", "sequence": "0", "changed": true}` を返す。クライアントは `interpreter-list` を取り直す。
  * `since_sequence` より新しい可視範囲の変更がある場合は、`{"reset_required": false, "watch_epoch": "hex32", "sequence": "45", "changed": true}` を返す。
  * 期限内に可視範囲の変化がなければ `{"reset_required": false, "watch_epoch": "hex32", "sequence": "<current_visible_seq>", "changed": false}` を返す。差分を溜め込まず、受信側は `changed: true` で必要時に `interpreter-list` / `describe` を取り直す。

### 4.3 呼び出し・キャンセル

#### `POST /app/v1/interpreter-call`

* 本文（320 KiB 以下）:
  ```json
  {
    "invocation_id": "省略可: 呼び出し元が生成する hex32",
    "provider": "wiki/2hop",
    "provider_id": "省略可: 特定の provider_id へピン留めする場合",
    "manifest_digest": "省略可: 特定の manifest_digest へピン留めする場合",
    "input": { "content_id": "..." },
    "timeout_ms": 10000,
    "no_cache": false
  }
  ```
  * `invocation_id`: 呼び出し元が生成する 32 バイト小文字 hex。省略時はノードが生成するが、**同期 HTTP 実行中に別リクエストから `interpreter-cancel` を行うには呼び出し元が採番して渡す**こと。同一アプリ内で現在実行中の `invocation_id` との重複は 409 `invocation_id_conflict`。
  * **認可チェック順とピン留め不一致の境界**: まず `provider`（名前）に対して呼び出し元アプリの `call_patterns` を検査し、権限外は存在漏洩を防ぐため 403 `forbidden`（または 404 `not_found`）とする。認可済みの名前に対してのみ、指定された `provider_id` / `manifest_digest`（ピン留め）が現在の `approved` 登録と一致しない場合に 409 `interpreter_mismatch` を返す。
    * **クライアント規約**: `interpreter-list` / `describe` で取得した manifest・スキーマを前提に呼び出すクライアント（HTTP MCP Server・Folio・`wiki-lsp` 等）は、**必ず取得済みの `provider_id` と `manifest_digest` を両方指定して呼び出し**、409 `interpreter_mismatch` を受けた場合は `describe` を取り直すこと。
  * `input`: JSON 値（省略時は `null`。深さ 128・要素合計 32,768・符号化後 **256 KiB 以下**）。v1 の `contents` 引数および `interpreter-call-stream` は廃止する。
  * `timeout_ms`: 100〜120,000 ms（省略時 10,000 ms）。
  * `no_cache`: 省略時 `false`。**Provider 内部のメモ化キャッシュを迂回して再計算させるヒント**（Folio の手動再実行など）。Subscribe の遅延を解消して最新の Harmion 状態へ追いつく保証（同期的な `frontier-wait` 相当）ではない。

* **世代固定の不変条件**: 各呼び出しは開始時点でルーティング先セッションの `(provider_id, manifest_digest)` に束縛される。実行中に manifest が更新されても、進行中の旧世代呼び出しの応答には必ず**呼び出し開始時点の `manifest_digest`** を返し、更新後の新 digest として旧世代の応答を返さない。

* 成功応答（HTTP 200、本文合計 32 MiB 以下）:
  ```json
  {
    "invocation_id": "hex32",
    "provider_id": "hex32",
    "manifest_digest": "hex32",
    "status": "ok",
    "partial": false,
    "watermark": null,
    "data": { "pages": [] },
    "displays": [
      { "media_type": "text/markdown", "text": "- [[Page A]]\n- [[Page B]]" },
      { "media_type": "image/png", "encoding": "base64", "data": "...", "alt": "2-hop graph" }
    ]
  }
  ```
  * `data`: 必須（任意の JSON 値）。機械消費・HTTP MCP Server・アプリ内処理の正本。
  * `displays`: 任意配列（省略時は空配列扱い、最大 16 要素）。人間向け即時描画および MCP マルチモーダル返却用。
    * 許可する `media_type` は以下の **許可リストのみ**:
      * テキスト系: `text/plain`、`text/markdown`（`text` フィールド必須）
      * ラスター画像系: `image/png`、`image/jpeg`、`image/webp`（`encoding: "base64"` と `data` フィールド必須、`alt` 任意文字列 256 バイト以下）
    * `text/html`、`image/svg+xml`、その他許可リスト外の `media_type` はノードが拒否し、呼び出し元へ 502 `interpreter_invalid_response` を返す。
  * `partial`: 省略可（既定 `false`）。上限や一部データ欠損により部分結果であることを示す印（Folio の「一部」表示等に使用）。
  * `watermark`: 省略可（既定 `null`）。Provider が任意の不透明文字列（最大 256 バイト）で参照済み状態位置を返すための拡張欄。

* アプリケーションエラー応答（HTTP 200）:
  ```json
  {
    "invocation_id": "hex32",
    "provider_id": "hex32",
    "manifest_digest": "hex32",
    "status": "error",
    "error": {
      "code": "not_found",
      "message": "content_id does not exist in wiki index",
      "details": {}
    }
  }
  ```
  * `code`（1〜64 バイト `[a-z0-9._-]`）、`message`（1024 バイト以下）、`details`（任意 JSON、256 KiB 以下）。

#### `POST /app/v1/interpreter-cancel`

* 本文: `{"invocation_id": "hex32"}`
* 呼び出しを開始したアプリのみ実行可（他アプリは 403、未知・完了済みは 404）。
* 待機中の `interpreter-call` を HTTP 409 `interpreter_cancelled` で終了し、Provider WS へ対応する `call_id` の `interpreter.cancel` 通知を送る。応答は `{"cancelled": true}`。
* 呼び出し元の HTTP 接続が途中で切れた場合も、ノードは自動的に `interpreter.cancel` を送ってリソースを回収する。

## 5. Provider WebSocket プロトコル（v2）

### 5.1 接続・認証・セッション寿命

* エンドポイント: `GET /provider/v2/connect`（ローカルは HTTP over UDS 上の WebSocket Upgrade、Android SDK は暫定 pinned loopback HTTPS）。
* 必須ヘッダー: `Authorization: Bearer <access_token>`、`Upgrade: websocket`、`Connection: Upgrade`、`Sec-WebSocket-Version: 13`、`Sec-WebSocket-Key`。`Origin` ヘッダー付き接続は拒否（403）。ブラウザ Provider・OAuth ticket 経路は存在しない。
* **セッション寿命とトークン更新**:
  * 接続確立時の access token は最長 10 分で期限切れとなるが、**確立済みの Provider WS セッション自体は access token 期限切れで切断しない**。セッションはアプリ失効、または TCP/UDS 切断・Pong タイムアウトまで維持される（個別の grant 縮小・revoke 等は §5.2 の個別 detach で扱う）。
  * 再接続時に 401 を受けた場合、Provider クライアント（`harmion-client`）はプロセス内の他コンポーネント（通常 App API / Subscribe）と **単一の refresh ゲート** を共有し、ディスク上の最新資格情報を読み直してから必要なときだけ refresh する（消費済み refresh token の再提示による family 失効を防ぐ）。
* **半切断検知（Ping / Pong）**:
  * ノードは 20 秒ごとに WebSocket Ping を送信する。
  * **10 秒以内に Pong が返らない場合、半切断とみなしてセッションを即座に閉じ**、そのセッションに attach されていた全 `provider_id` の進行中呼び出しを 503 で終了する。

### 5.2 1 接続での多重化（`attach` / `detach` / `detached`）

1 本の WS 接続上で、同一アプリが所有する複数の `provider_id` を動的に attach / detach できる（`systemw` のインスタンス増減・再起動と連動）。

* **Attach 要求（Provider → ノード）**:
  ```json
  {
    "jsonrpc": "2.0",
    "id": "req-1",
    "method": "interpreter.attach",
    "params": {
      "provider_id": "hex32",
      "manifest_digest": "hex32"
    }
  }
  ```
  * 成功応答（ノード → Provider）:
    ```json
    {
      "jsonrpc": "2.0",
      "id": "req-1",
      "result": {
        "attached": true,
        "provider_id": "hex32",
        "manifest_digest": "hex32",
        "name": "wiki/2hop"
      }
    }
    ```
  * 検証: `provider_id` が `approved`、同一アプリ所有、`provide_patterns` 一致、`reads ⊆ Read<Filter>`、かつ **`manifest_digest` が DB 上の現行 `manifest_digest` と一致**することを検証する。
  * 違反時は JSON-RPC error（`-32010` 未承認・権限不足、`-32011` 不一致、`-32012` 同一接続二重 attach、`-32013` `manifest_digest` 不一致）を返す（接続全体は切らず、該当 attach のみ拒否）。
  * **同一 WS 接続上での `manifest_updated` drain 中の再 `attach`**: `manifest_updated` により旧 `manifest_digest` を `draining: true` にした直後、同じ WS 接続から新しい `manifest_digest` で `interpreter.attach` が来た場合は `-32012`（同一接続二重 attach）で拒否せず、旧 generation は drain を継続し、新 generation を active として昇格させる。`-32012` は同一 `(provider_id, manifest_digest)` の重複 attach のみに返す。

* **Detach 要求（Provider → ノード）**:
  ```json
  {"jsonrpc":"2.0","id":"req-2","method":"interpreter.detach","params":{"provider_id":"hex32"}}
  ```
  * 成功応答（ノード → Provider）:
    ```json
    {"jsonrpc":"2.0","id":"req-2","result":{"detached":true,"provider_id":"hex32"}}
    ```
  * Provider からの `detach` 要求を受理した時点で、ノードは該当 `provider_id` への新規ルーティングを停止し、進行中呼び出しは 503 で即座に打ち切る（以後に届いた同 `provider_id` の応答は破棄する）。

* **ノード発の個別 Detach 通知（ノード → Provider）**:
  1 本の WS 接続上の他 Provider を巻き込まず、特定の `provider_id` だけを停止・切り替えるために使用する。
  ```json
  {
    "jsonrpc": "2.0",
    "method": "interpreter.detached",
    "params": {
      "provider_id": "hex32",
      "manifest_digest": "hex32",
      "reason": "revoked | superseded | manifest_updated | grant_narrowed | replaced_by_new_session | unregistered",
      "draining": true
    }
  }
  ```
  * **`detach` と in-flight 応答の競合規則**:
    * `draining: true`（`manifest_updated` / `replaced_by_new_session` / `superseded` の置換時）: 新規呼び出しのルーティングは停止済みだが、すでに送信済みの `call_id` に対する応答は個別の `timeout_ms` 満了（上限 120 秒）まで受理し、開始時点の `manifest_digest` を付けて呼び出し元へ返す。
    * `draining: false`（`revoked` / `grant_narrowed` / `unregistered`）: 即時打ち切り。進行中呼び出しは 503 で終了し、以後に届いた応答は破棄する。

* **グレースフル切り替え（drain）**:
  * すでに別セッションへ attach 済みの `provider_id` に対して新しいセッションから有効な `attach` が来た場合、ノードは新規呼び出しのルーティングだけを即座に新セッションへ切り替え、旧セッションへ `interpreter.detached`（`reason: "replaced_by_new_session"`, `draining: true`）を送る。

### 5.3 呼び出し・ノード発行 `call_id`・出力チャンク・キャンセル

別アプリ同士が同じ `invocation_id` を同時に指定しても Provider WS 上で相関が衝突しないよう、ノードは呼び出しごとにノード内一意な **`call_id`（32 バイト小文字 hex）** を発行し、Provider WS 上の JSON-RPC `id` および `params.call_id` には常に `call_id` を使用する（呼び出し元 App API の `invocation_id` との対応はノード内部で保持する）。

* Invoke 要求（ノード → Provider）:
  ```json
  {
    "jsonrpc": "2.0",
    "id": "call_id_hex32",
    "method": "interpreter.invoke",
    "params": {
      "call_id": "call_id_hex32",
      "provider_id": "hex32",
      "manifest_digest": "hex32",
      "name": "wiki/2hop",
      "contract_version": 2,
      "input": { "content_id": "..." },
      "no_cache": false,
      "deadline_ms": 10000
    }
  }
  ```
* **通常応答（256 KiB 以下）**: Provider は `id = call_id` の JSON-RPC result で `{ "status": "ok", "partial": false, "watermark": null, "data": ..., "displays": [...] }` または `{ "status": "error", "error": {...} }` を 1 フレームで返す。
* **チャンク応答（256 KiB 超〜32 MiB）**: 1 本の WS 接続で多重化された他呼び出しの Head-of-Line Blocking を防ぐため、符号化結果が 256 KiB を超える場合は 256 KiB 以下のテキストフレームへ分割して送信する。
  1. `{"jsonrpc":"2.0","method":"interpreter.result.start","params":{"call_id":"call_id_hex32","total_bytes":1234567,"chunks":5}}`
  2. `{"jsonrpc":"2.0","method":"interpreter.result.chunk","params":{"call_id":"call_id_hex32","seq":0,"payload":"<UTF-8 slice>"}}`（`payload` は 256 KiB 以下の **UTF-8 文字境界** スライス、`seq` は 0 から連続、最大 160 チャンク）
  3. `{"jsonrpc":"2.0","id":"call_id_hex32","result":{"chunked":true,"total_bytes":1234567,"sha256":"hex32"}}`
  * ノードは全チャンクを結合し、`total_bytes`・`sha256`・**v2 応答エンベロープの構造（`status`/`data`/`displays`/`error` の型とサイズ上限）・`displays` 許可リスト**を検証したうえで、呼び出し元へ HTTP 200 の JSON 応答として返却する（`output_schema` 自体の JSON Schema バリデーションは行わない）。
* **キャンセル（ノード → Provider）**:
  ```json
  {"jsonrpc":"2.0","method":"interpreter.cancel","params":{"call_id":"call_id_hex32"}}
  ```

### 5.4 容量・同時実行・メモリ予算

| 項目 | 上限 | 超過時 |
| ----- | ----- | ----- |
| ノード全体同時呼び出し | 32 件 | 429 `interpreter_capacity` |
| アプリごと同時呼び出し | 8 件 | 429 `interpreter_capacity` |
| Provider ごと同時呼び出し | `min(manifest.max_concurrency, 32)`（既定 8） | 429 `interpreter_capacity` |
| 呼び出し `input` サイズ | 256 KiB（App API 要求全体 320 KiB） | 413 `interpreter_input_too_large` |
| 単一応答サイズ（`data` ＋ `displays` 含む JSON 全体） | 32 MiB | 502 `interpreter_invalid_response` |
| WS 単一フレームサイズ | **1 MiB**（出力チャンク推奨 256 KiB） | WS close 1009 |
| **ノード全体の応答受信・組立総バッファ上限** | **64 MiB** | 進行中の過大チャンクを中断し 503 `interpreter_buffer_exhausted` |

* 32 MiB 応答が複数並行してノードのメモリを枯渇させるのを防ぐため、ノードはチャンク組立バッファの合計を **64 MiB** で予算管理し、残予算を超える `interpreter.result.start` は受理せず呼び出し元へ 503 を返す。
* **64 MiB 応答組立バッファ予約の解放不変条件**: チャンク組立バッファの予約は、正常完了だけでなく **HTTP 切断・キャンセル・timeout・WS 切断・チャンク検証失敗のいずれの終了経路でも確実に解放**する（例: 呼び出し状態の Drop ガードで予算を返却し、どの失敗経路でも解放漏れ・二重解放を起こさない）。
* 429 応答には可能な限り `Retry-After`（秒）を含める。

## 6. 管理プレーン操作（所有者専用）

管理操作は App API ではなく管理プレーン（UDS / SSH stdio / Android in-process）で提供する。R2 操作は `enforce=1` で所有者 SSH 署名（SSHSIG）と `owner_audit` 記録を必須とする。

* `interpreter-list` / `interpreter-describe`（R0）: 全アプリ・全状態（`pending` / `approved` / `superseded` / `unregistered` / `revoked`）と接続状態、`owner_app_id` / `owner_app_name`（OAuth クライアントを持たないアプリでは `null` 許容、表示側は `app_id` 短縮へフォールバック）、および名前ごとの tombstone 状態を返す。管理プレーンの `interpreter-list` は `{"providers": [...], "tombstones": ["..."]}` を返し、各 Provider 項目と `interpreter-describe` の結果に `tombstone`（その名前の有効な tombstone が立っているか。同名の `approved` 登録が存在する間は、古い `revoked` 行が残っていても `false`）を含める。`tombstones` 配列も有効な tombstone 名だけを列挙する。管理プレーンの `interpreter-describe` で `name` を指定した場合は、その名前の `approved` 登録を優先して代表 1 件を返し、該当する `approved` が存在しない場合は作成時刻が最新の登録 1 件を返す。
* `interpreter-approve`（R2）: `{"provider_id": "hex32", "expected_manifest_digest": "hex32", "replace": false}`。
  * `pending` のみ対象（`superseded` / `unregistered` / `revoked` は不可）。
  * `pending` 以外の状態（すでに `approved` 等）に対する `interpreter-approve` は冪等成功とせず、409 `interpreter_not_approved` で拒否する。
  * `expected_manifest_digest` が現在の登録の `manifest_digest` と一致しない場合は 409 `interpreter_mismatch` で拒否し、所有者に再確認させる（TOCTOU 対策）。
  * 同名の `approved` 登録が存在し `replace: false` なら 409 `interpreter_name_conflict`。`replace: true` なら既存を `superseded` にし、旧セッションへ `interpreter.detached`（`reason: "superseded"`, `draining: true`）を送る。
  * 対象名に `revoked` tombstone がある場合は TUI で「過去に revoke された名前の再許可」を明示表示し、承認成功時に tombstone を解除する。
  * 登録元アプリの現行 `provide_patterns` と `reads ⊆ Read<Filter>` を再検査する。
* `interpreter-revoke`（R2）: `{"provider_id": "hex32"}`。登録を `revoked` にし、その `name` に tombstone を立て、実行中 attach へ `interpreter.detached`（`reason: "revoked"`, `draining: false`）を送って即時停止する。
* **承認画面の委譲明示**: TUI / CLI の `connect-approve`・`change-grants` および Android の接続承認画面（`ApprovalActivity` / Apps 画面）でワイルドカードパターン（`wiki/*` や `*`）を含む `provide_patterns` / `call_patterns` を承認する際、次を明示表示する。
  * `provide_patterns`: 「この名前空間に将来追加・更新される Provider を追加承認なしで提供可能にする」
  * `call_patterns`: 「この名前空間に将来追加される Provider を含め、各 Provider の登録元アプリが持つ `Read<Filter>` の範囲から算出された出力の受け取りを許可する」
  * Android は接続承認を `ApprovalActivity` に統一し、Apps 画面は検証済み grant を持つ pending だけ承認画面を開ける。承認画面は tombstone の再許可と既存占有名の置換を警告し、Interpreter 一覧を取得できない場合は承認せず fail closed する。Provider の title・description・owner 名などの untrusted テキストは表示前に無害化する。
* **OAuth クライアントの grant 拡大**: 既存 OAuth クライアントの grant 拡大は、アプリからの再接続要求（`connect-start`）に対する所有者の `connect-approve` を経由する。`/app/v1/oauth-token` の認可コード交換・refresh は既存 grant の資格情報を発行するだけで、grant を拡大しない。
* **`connect-approve` の `expected_manifest_digests`**: 置換を伴う承認で `expected_manifest_digests` を指定した場合、置換対象名のエントリが欠落していても 409 `interpreter_mismatch` として拒否する（未検証の置換を許可しない）。

## 7. 統合接続（`connect-start` version 3）

アプリ初回接続と初期 Provider 登録を 1 回の R2 承認にまとめる統合接続は、v2 のパターン認可に合わせて `version: 3` offer を追加する。

```json
{
  "version": 3,
  "name": "harmion-mcp",
  "grants": {
    "read": { "type": "kinds", "kinds": ["wiki", "mote"] },
    "call_patterns": ["wiki/*", "mote/*"],
    "provide_patterns": []
  },
  "providers": [],
  "provider_replace": false
}
```

* 未認証エンドポイントの DoS 緩和のため、**要求本文全体の上限は 512 KiB**、`providers` は最大 16 件までとする。多数の大きな manifest を登録するランタイム（`systemw` 等）は `providers: []` で接続承認を先に完了し、取得した資格情報で `interpreter-register` を 1 件ずつ呼ぶ運用とする。
* `grants.write` を省略した場合は書き込み権限なしとして扱う。
* `providers` 全件が `provide_patterns` に一致し、`reads ⊆ grants.read` を満たすことを検証する。
* 既存の `connect-status`・`connect-cancel`・`connect-complete`・`POST /app/v1/oauth-token` の状態機械は `app-api.md` と同一。TUI の承認画面で既存占有名と衝突する場合は置換を明示確認し `replace: true` を送る。
* `connect-approve` で既存占有名の置換（`replace: true`）を承認する場合、任意フィールド `expected_manifest_digests`（`name -> manifest_digest` マップ）を指定できる。指定時は各置換対象の `manifest_digest` 一致を検証し、不一致または置換対象名がマップに欠落している場合は 409 `interpreter_mismatch` を返す。
* 既存 OAuth クライアントの grant 拡大（`Read` / `Write` の拡張や `provide_patterns` / `call_patterns` の追加）も、この `connect-approve` 経由でのみ行う。token endpoint は grant を変更しない。

## 8. エラーコード一覧（v2 追加・変更分）

| HTTP | code | 意味 |
| ----- | ----- | ----- |
| 400 | `invalid_request` | manifest・パターン・timeout・入力 JSON・未知フィールド不正 |
| 401 | `unauthenticated` | 資格情報不明・失効・期限切れ |
| 403 | `forbidden` | `provide_patterns` / `call_patterns` 不足、`reads` が `Read<Filter>` を超過、他アプリ操作 |
| 404 | `not_found` | Provider または invocation が不在・不可視 |
| 409 | `interpreter_name_conflict` | 管理プレーン承認時に同名 `approved` が存在し `replace: false` |
| 409 | `interpreter_mismatch` | 指定した `provider_id` / `manifest_digest`（または `expected_manifest_digest`）と現在登録が不一致 |
| 409 | `interpreter_not_approved` | 管理プレーン承認対象が `pending` 以外（`approved` / `superseded` / `unregistered` / `revoked`） |
| 409 | `invocation_id_conflict` | 同一アプリで実行中の `invocation_id` と重複 |
| 409 | `interpreter_cancelled` | 呼び出し元によるキャンセル |
| 413 | `interpreter_input_too_large` | 呼び出し本文または `input` 上限超過 |
| 429 | `interpreter_capacity` | 同時実行上限または登録件数上限超過 |
| 502 | `interpreter_invalid_response` | Provider 応答の契約違反、32 MiB 超過、許可外 `media_type` |
| 503 | `interpreter_unavailable` | Provider 未接続・セッション消失・半切断・manifest 更新後の再 attach 待ち |
| 503 | `interpreter_buffer_exhausted` | ノード全体の応答バッファ予算（64 MiB）超過 |
| 504 | `interpreter_timeout` | `timeout_ms` 内の応答なし |

## 9. v1 からの主な廃止・変更点と移行方針

* **廃止**: `interpreter-call` の `contents` 引数（編集トークン押し込み）、`default_query`、`interpreter-call-stream`、`MAX_CALL_CONTENTS = 256`、boolean `call` / `provide` / `provide_names`、単数 `display`（テキスト 64 KiB 限定）、ブラウザ Provider・OAuth ticket・`manage_apps` 参照。
* **追加**: 階層名前空間、対称な `provide_patterns` / `call_patterns`、C 案動的登録（OAuth 非失効）と `revoked` tombstone、`interpreter-unregister` / 管理プレーン `interpreter-revoke`、`interpreter-approve` の `expected_manifest_digest`、`interpreter-list`/`watch` の `watch_epoch`＋`sequence` 連携（可視範囲フィルタ）、`owner_app_id`/`owner_app_name` 開示、LSP/MCP 向け manifest 拡張、`displays` 配列（テキスト・ラスター画像、合計 32 MiB）、1 接続 WS 多重化と `manifest_digest` 結合、ノード発 `interpreter.detached`、ノード発行 `call_id`、Pong タイムアウト、グレースフル drain、呼び出し元採番 `invocation_id`、`provider_id` / `manifest_digest` ピン留め。
* **一斉移行と正本文書の同時更新**: `node-management.md` D-68 と同様、v1 と v2 の長期二重運用は行わず、ノード・`harmion-client`・`wiki-server`・Folio Desktop を一斉に v2 へ切り替える。契約確定・実装切替と同時に、`docs/core/requirements.md` §7 および `docs/core/app-api.md` §5 に残る旧 v1 記述（「Provider に Read 権限を渡さない」「呼び出し元がスナップショットを渡す」等）も本契約に合わせて更新する。
* **既存 DB 移行**: 既存 v1 DB（v25→v26）からの移行では次を適用する。
  * **旧 v1 `interpreters` 行**: `approved` / `pending` 行はすべて `superseded` へ遷移させ（`revoked` tombstone は立てない）。v2 `decode_manifest` で読めない旧 manifest（`contract_version: 1`・`default_query` を含む等）は legacy decode を保持せず、最小限の有効な v2 `ProviderManifest` プレースホルダ（`contract_version: 2`、`reads: []`、`input_schema` / `output_schema` は `{"type":"object"}`）へ変換する。旧 `name` が v2 名前空間文法に適合しない場合は `legacy/<sanitized>` へ正規化し、`name` カラムと `contract_version` カラムも manifest に整合させる。
  * **旧 grant の fail-closed 移行**: 旧 `provide = 1` かつ `app_provide_names` / `provide_names` が空の行は、v1 の「空＝毎回所有者承認」を v2 の「`*`＝自動承認」へ広げないよう `provide_patterns: []` へ変換する。具体的な名前が列挙されている場合のみ、v2 名前空間文法に適合する個別パターンへ変換し、不適合な旧名は除外する。`connection_requests` の旧 grant JSON も同じ規則で正規化する。
  * **旧管理フラグ行**: 旧 `manage_apps = 1 OR manage_nodes = 1` のアプリ行は移行トランザクション内で直接失効させる（`revoked = 1`、grant を空にし `provide_patterns: []`・`call_patterns: []`、関連 `oauth_families` / `oauth_codes` を削除、関連 `interpreters` を `superseded` 化）。起動処理は v2 grant の形から旧管理行を推測しないため、正規に `read=all` / `write=all` / `provide_patterns=["*"]` / `call_patterns=["*"]` を持つ通常アプリは失効させない。

## 10. 設計根拠（Rationale / レビュー論点への回答）

### 10.1 Provider 専用の Read-only principal 分離を採らない理由

* **同一プロセス内では隔離にならない**: `wiki-server` や `systemw` のように通常アプリ資格情報（広い `Read` / `Write` を持つ）と同一プロセス内で動作する Provider に対して別個の Read-only トークンを発行しても、Provider 実装が裏で通常トークンを使うことをノード側から防ぐことはできない。資格情報と refresh 管理が二重になり、token family 失効事故のリスクだけが増える。
* **Harmion の信頼境界との整合**: Harmion は OS ユーザー配下のプロセスに対するサンドボックス強制を行わず、信頼の単位を登録元アプリに置く（`requirements.md` §6.3, §7.1）。インスタンス単位の隔離は `systemw`（Wasmtime ＋ `ext-harmion`）側の責務として分離する。
* **代替策**: `reads` を申告・開示項目と明記したうえで `reads ⊆ app.Read<Filter>` をノードが検査し、複数 kind Content の可視性規則と `Call` 委譲の実質範囲（§2.3）、`Write` の非強制性（§1.1）、および `owner_app_id` / `owner_app_name` の開示を契約に明文化する。

### 10.2 動的登録・manifest 更新ごとに R2 再承認を求めない理由

* **対話 R2 原則（D-67）との両立**: Harmion の管理プレーンは完全非対話の R2 を許さない。`systemw` がインスタンスを追加・更新するたび、あるいは LSP/MCP 用の `description` や `examples` を微修正するたびに R2 署名を求めると、二重承認となり動的ホスト運用が破綻する。
* **委任の境界と安全弁**: `Provide<Pattern>` / `Call<Pattern>` の付与時点で当該名前空間の運用を委任する（TUI/CLI/Android 承認時に明示表示）。そのうえで、① `reads` が現行 `Read<Filter>` を超える無断権限拡大はノードが拒否、② 他アプリ占有名の置換（`replace`）と `revoked` tombstone からの復活は `expected_manifest_digest` 付き R2 承認を必須化、③ `attach` に `manifest_digest` を結合し更新時は旧 generation を drain/detach、④ manifest を読んで呼ぶクライアント（MCP・Folio 等）は `provider_id` と `manifest_digest` を必ずピン留めする規約で古いスキーマ呼び出しを防ぐ。承認時の委任と tombstone 警告は TUI/CLI と Android の両方で表示する。

### 10.3 `watermark` とノード内キャッシュを必須化しない理由

* **契約の責務分離**: Provider に必須とするのは「Harmion に対する書き込みなし・現在時刻非依存・再試行で Harmion の状態を壊さない」ことであり、厳密な線形化キャッシュではない。Subscribe ベースの増分インデックスは本質的に結果整合であり、全 Provider に厳密な watermark 追跡を強制すると実装負担が過大になる。
* **代替策**: クライアント側のキャッシュは TTL や明示的更新契機による best-effort とし、`no_cache` も Provider 内メモ化の迂回ヒントに限定する。将来必要になった場合のために任意の `watermark` 欄だけを残す。
