# App APIの契約

状態: 実装済み（契約）/ 対象: App API（native: HTTP over UDS、Android SDKデータプレーンは暫定pinned loopback HTTPS）
最終更新: 2026-12-30
正となる実装: [crates/net-native/src/app.rs](../../crates/net-native/src/app.rs)、[crates/protocol](../../crates/protocol)

現在のnative実装では、ローカル App API は Unix Domain Socket 上の HTTP `POST /app/v1/{operation}` を使う（証明書固定の loopback HTTPS・Host/Origin 検査・ブラウザ OAuth は廃止）。保存要求はHRQ-v1（32バイトトークン）またはHRQ-v2（可変長トークン）で、返却値は明示的なJSON view。接続要求は `connect-start`（version 3 offer）→所有者承認→`connect-status`→`connect-complete`（単回 code）→ローカル token endpoint `oauth-token` で access/refresh に交換する。アプリは `connect-cancel` で自分の保留要求を取り下げられる。Android SDK アプリは別UIDでノードアプリのUDSに届かないため、当面は証明書固定のloopback HTTPSを暫定維持する。

取得・編集・購読・検索・接続認可の契約。公開済みの Query・Search・Subscribe の転送形式はそれぞれの節に記録する。管理操作（承認、アプリ・grant、所有者、export、sync-status、members 等）は App API ではなく所有者専用の管理プレーン（UDS / SSH stdio、[node-management.md](node-management.md)）が提供する。

## 1. 操作の分類

| 分類 | 操作 |
|---|---|
| Content | get、create、edit、get_conflicts、resolve、delete、keep、restore、save-batch |
| 読み出し・購読 | query、search、subscribe、resume、unsubscribe |
| Interpreter | list、describe、watch、register、unregister、call、cancel、提供元の接続 |
| 接続・同期状態 | capabilities、permissions、frontier、frontier-wait、connect-start/status/cancel/complete、oauth-token |
| 管理（所有者専用・管理プレーン） | アプリ認可・失効・grant変更、承認受信箱、ノード追加・退役、Provider承認、sync-status、metrics、export、所有者鍵・enforce |

App API はアプリ資格情報と grant だけを検査する。管理操作や管理権限をアプリ grant に付与しない（`manage_apps`/`manage_nodes` は廃止）。利用アプリの入口とノード間 Peer API は区別する。

## 2. 取得と編集

get/queryのContentは、ID、通常本文、属性、kinds、不透明な編集トークン、`created_at`・`updated_at`、本文の選択版ID `body_update_id`、公開可能な競合情報を返す。`created_at` は作成更新を受け入れた時刻、`updated_at` は通常表示に選ばれた項目版の編集時刻の最大値で、どちらも符号付きUnix epoch UTCマイクロ秒の10進文字列。どちらも表示用で、因果関係や版の同一性の判定には使わない。削除とkeepは項目版を更新しないため `updated_at` を動かさない。競合候補の詳細は別取得とする。部分取得を導入する場合、取得していない項目を暗黙に編集元へ加えない。

`body_update_id` は通常表示に選ばれた本文更新の `update_id`（32バイトの16進）で、本文の版を識別する。購読通知・取得結果を自分の保存結果の `update_id` と照合し、自分の保存の通知と別の書き手の更新を区別するために使う。同じ本文でも版が異なれば ID は異なる。Content をまたぐ因果順序や編集時刻の比較には使わない。旧ノードはこのフィールドを返さないため、クライアントは欠落時に `updated_at` と本文の一致でフォールバックする。

get/queryは既定で編集トークンを返す。要求ヘッダー `x-harmion-edit-tokens: none` を付けると表示専用の読み取りになり、応答に `edit_token` を含めない。閲覧のみのアプリはこれを使い、編集の直前にgetでトークンを取り直す。値は `none` または `edit`（既定）で、重複・不正値は400。このヘッダーはget/queryだけに適用し、購読と競合取得は常にトークンを返す。

要求ヘッダー `x-harmion-edit-token-format: 2` を付けたクライアントには、basisを封入した自己記述トークンを返す。省略または `1` は従来の32バイトのトークンで、保存行を使う。v2はノードローカル鍵で封をし、再起動後も検証でき、30日を超えると `token_expired` になる。鍵の作り直し（リストア先など）や別ノードのv2トークンも不明トークンとして `token_expired`（410）になる。取得・購読・保存・競合取得で同じ形式を要求できる。Mote HUD・Mote CLI・Android FFIはv2、`harmion` CLI・管理アプリ・wiki-serverはv1を要求する。basisが125件を超えるContentはv2を要求しても32バイトの保存トークンへフォールバックするため、クライアントはトークンを長さで分類しない。

editはContent ID、編集トークン、request_id、変更項目を受け取る。属性のset/unsetとkindの所属変更を明示し、省略項目は変更しない。配列は全体をsetする。

- 古い編集元でも有効なら受理し、必要なら競合にする。
- 解釈できないトークンはエラーにし、最新の編集元へ差し替えない。
- 編集トークンは使い捨てにしない。同じ編集元から別要求を保存すると別の枝になり得る。
- 同一request_idでの同じ要求は元の保存結果を返す。別要求への使い回しはエラー。
- トークンは権限を付与しない。保存時に現在のWriteを検査する。
- 編集トークンとrequest receiptは、作成から30日を下限に保持し、その後回収する。ただしDB保護のためreceipt本文の合計が64 MiBを超える場合は、古いreceiptを前倒しで回収する（処理中のrequest自身は除く）。回収済みまたは不明なトークンでの保存は HTTP 410 と `{"error":"token_expired"}` を返すので、アプリはgetで取り直す。receiptが回収された後の同じrequest_idの再送は、元の結果を返せず新しい更新になり得る。方針導入前の既存行は削除しない。

保存成功はローカル永続化の成功であり、その値が通常表示に選ばれることを保証しない。HTTP 200 の保存結果は、`update_id` と `saved: true` に加えて、この保存が作ったbasisの `edit_token`、`created_at`、`updated_at`、公開可能な `conflicts`、`deletion_conflict` を返す。`edit_token` は `view` の有無によらず返すため、受理された保存がアプリを古いbasisに残さない。Readがない場合 `conflicts` は空にする。Readがあり、応答の上限内に収まるときは、`view` に保存直後の通常値・`edit_token`・`created_at`・`updated_at`・`body_update_id`・競合情報を返す。どの read view も同じ形で、`view` の `edit_token` は receipt の `edit_token` と同じ値。receipt の `update_id` はこの保存が作った更新であり、本文を変更しない属性・kind の保存では `view.body_update_id` と一致しない。閲覧できる `view` が上限を超える場合は `view: null` と `view_error: "response_too_large"` を返す。receiptのうち `conflicts` だけがContentの大きさに比例するため、それ単体で応答上限を超える場合は空にして `conflicts_omitted: true` を返す。同じ要求を再送しても、元の更新ID・編集トークン・保存完了を取得できる。SDKは編集バッファを保持する。

nativeのget・conflicts・inspectは、認可・可視性を検査した後、返す内容全体のJSONサイズを編集トークン発行前に計測する。8 MiBを超える場合は HTTP 413 と `{"error":"response_too_large"}` を返し、新しい編集トークンやそのbasisを保存しない。本文・属性・競合候補を一部落として成功にはしない。最終JSONの符号化も書き込みごとに上限を検査する。これは応答生成と失敗した取得によるDB増加の制限であり、Contentの全履歴読込みやprojection全体のメモリ上限を保証するものではない。保存要求は上記のとおりreceiptを返し、大きなviewを理由に保存済み結果を失敗扱いしない。

保存要求の本文はrecord上限の1 MiBまでとする。単一Contentのストリーム／ページ取得はv1では提供せず、応答上限を超えるContentは413で失敗する。これは未実装の契約であり、部分的な取得を成功として扱わない。

get_conflictsは権限内の候補と解決トークンを返す。resolveは解決する項目と候補を明示して新しい更新を作る。候補の一つをそのまま選ぶ場合も新しい解決更新とする。複数項目を一度に解決できるが、取得した全競合を自動的に対象にしない。未確認の並行更新は残す。

### 競合候補の選択と本文の三者マージ

保存の `Select` は、解決または管理トークンが固定した候補の版 ID を指定する。置き換える版 ID も列挙し、選択した版をそこに含める。属性の unset と null、kind の所属と非所属はそれぞれ候補の値をそのまま使う。kind の選択と削除済み Content の復元には全権限と管理画面で取得した範囲が必要。保存要求の形式は[HRQ-v1/v2](../../contracts/app-save-v1.md)を参照。

CLI の選択 JSON は次の形を使う。版 ID は実際の64桁の16進値に置き換える。

```json
[
  {
    "field": {"type": "attribute", "namespace": "wiki", "key": "title"},
    "version": "SELECTED_VERSION",
    "replaces": ["SELECTED_VERSION", "OTHER_VERSION"]
  }
]
```

`POST /app/v1/merge-input` は所有者専用。32バイトずつの Content ID、`inspect` の32バイト管理トークン（v2は未対応で400）、左・右の本文候補の版 ID、取得対象を指定する1バイトが続く。取得対象は `0` が共通本文版、`1` が明示した共通本文版（追加の32バイトが続く）、`2` が左、`3` が右。いずれもトークンが固定した2つの本文候補を検査する。

共通本文版は、2候補の因果履歴の共通部分における本文候補。返却は `status: "body"`、`version`、`text`。複数ある場合は `status: "choose_base"` と `versions` を返し、共通本文版がなければ `status: "no_base"` を返す。Rust SDK は取得した3つの本文から行単位の三者マージ案を作り、重なる変更を競合マーカーで示す。案の生成は履歴を更新せず、利用者が確認した本文と置換対象を指定して既存の `Resolve` で保存する。

## 3. QueryとSubscribe

queryは一回の固定スナップショットをページ取得し、購読を作らない。期限切れなら最初から取り直す。Query ASTと基本演算子はspecificationの6.1を参照。

### ネイティブの Query

- `POST /app/v1/query` は HQU v1 の開始要求または継続要求を受け取る。Rust SDK の `query` と `query_next` が型付き要求を符号化する。[コーデック](../../crates/protocol/src/query.rs)
- 開始時に Content ID の昇順で一致集合と編集元を固定する。各ページは取得時の資格情報で、固定時と現在の可視状態への Read を検査する。権限外や削除済みになった項目を飛ばすため、空のページでも `next` があれば続きがある。各項目の編集トークンは固定時の編集元に結び付く。
- 応答は `items` と `next` を持つ JSON。項目は get と同じ view。`next` はアプリに結び付いた不透明なカーソルを16進で表し、終端は `null`。カーソルの期限は開始から最大5分。別のアプリのカーソルや失効・未知のカーソルには HTTP 410 を返す。資格情報の失効は HTTP 401。
- ページごとの候補数は1〜32。応答のサイズ上限内でページを区切り、1件が上限を超える場合は HTTP 413。アプリごとに固定結果を同時に64件、版の参照を合計100万件まで保持し、上限超過では HTTP 429 を返す（ノード全体の上限はアプリ数×この値。AU-29）。期限切れの固定結果は新しい Query の開始時に削除する。
- Query の固定セッションを SQLite に置く理由と代償: 固定結果は Content ID と `update_id` の組とカーソルを持ち、条件 AST や検索語は保存しない（保存するのはこれに加えてアプリ ID、期限、版参照数、カーソル位置などの管理情報だけ）。編集トークンの basis を再構築せずに返すため、Content の更新と同じトランザクションで版参照を確定し、再起動をまたいでも最大5分の期限まで同じカーソルを扱えるようにしている。一方で読み取り要求が書き込みトランザクションと一時表への書き込みを伴う。これは Query の既存設計の判断であり、Search にそのまま適用する理由にはしない。Search の固定結果はプロセスのメモリだけに置き、Query を含む一時セッション表はバックアップに含めない。

### 条件の評価

型付き条件は `and`、`or`、`not`、kind所属、最終編集時刻の大小比較、名前空間とキーで指定する属性条件、競合状態からなる。空の `and` は真、空の `or` は偽。QueryとSubscribeは通常表示に選ばれた値を評価する。現在のRead Filterを独立に適用し、削除済みContentを結果から除く。削除と編集が競合中なら生存側の通常値を評価する。

`conflicted` は、項目の候補が複数あるContent、または削除競合中のContentに一致する。競合の有無は内部状態で判定するため、非公開kindの項目競合も一致に含む。公開viewの `conflicts` は従来どおり管理権限で絞る。削除済みContentは `conflicted` にも一致しない。

最終編集時刻は、通常表示に選ばれた項目版の `edited_at` の最大値。採用された属性のunsetやkindの非所属も、項目の版として計算に含む。削除やkeepでは項目の版を更新しない。復元では復元後に選ばれた項目の版を使う。比較値はUnix epochからの符号付きUTCマイクロ秒。ローカルの日付や時刻は、指定したタイムゾーンに従ってクライアント側で時刻範囲に変換する。

時計のずれがある端末からの編集で、通常表示の版が以前より古い時刻の版に置き換わることがある。その場合、最終編集時刻も戻り、時刻条件への一致が変わる。購読の追跡には購読の順序情報と再開カーソルを使う。

| 属性条件 | 評価規則 |
|---|---|
| `exists` | キーがあれば真。`null` と空文字を含む |
| `eq` | 型変換を行わず、属性値の構造的な等値で比較する。数値は正確な10進値、配列は順序と重複を含む。オブジェクトのキー順は評価に影響しない |
| `lt` / `lte` / `gt` / `gte` | 数値同士は正確な10進値、文字列同士はUnicodeのコードポイント順で比較する。型が一致しない値、`null`、真偽値、配列、オブジェクトでは偽 |
| `contains` | 属性が配列で、指定値に構造的に等しい要素があれば真 |
| `contains_any` / `contains_all` | 属性が配列で、指定値のいずれか／すべてと等しい要素があれば真。指定値の重複で必要な要素数は増えない。指定値が空なら `contains_any` は偽、`contains_all` は配列に対して真 |

属性が存在しない場合、その属性の条件は偽。`not` は評価結果を反転する。Read Filterと削除状態は `not` の対象外。演算子名は論理名で、転送形式はページング契約と合わせて定める。

### 検索

native 実装、Rust SDK、Android SDK は実装済み（2026-12-18）。

- `POST /app/v1/search` は HSQ v1 の開始要求または継続要求を受け取る。Rust SDK の `search` / `search_next` と Android SDK の `HarmionSession.search` / `searchNext` が型付き要求を符号化する。[コーデック](../../crates/protocol/src/search.rs)。一致・順位・索引の正本は [search.md](search.md)。
- 開始要求は検索文 `text`、欄 `fields`、Query と同じ型付き条件 `filter`、ページ件数 `limit` を持つ。検索文は正規化後 1〜1024 バイト・16語以下、欄は重複を除いて 1〜16 個（要求配列の重複は除去して扱う）、件数は開始・継続とも 1〜32。欄は `body` または属性キー（名前空間とキー）で、指定順を優先順位とする。欄を省略した場合は `body` のみ。空の検索文・条件不正・空の名前空間/キー・16欄超・件数範囲外は HTTP 400 `invalid_request`。
- 継続要求はカーソルとページ件数を持ち、開始時の検索文・欄・条件の固定結果を使う。条件を変えるには新しい開始要求を行う。固定結果とカーソルはノードプロセスのメモリだけに置き、DB・バックアップには保存しない。カーソルの期限は開始から最大5分で、ノード再起動後は失効する。別アプリのカーソルや失効・未知のカーソルには HTTP 410 `search_expired`、資格情報の失効は HTTP 401。
- 応答は `items`・`next`・`source`・`coverage`・`semantic`。`next` はアプリに結び付いた不透明なカーソルを16進で表し、終端は `null`。`source` は v1 で `"node"`、`coverage` は v1 で `"all"`（接続先ノードの通常表示のうち現在の資格情報で読める範囲。クラスタ全体ではない）、`semantic` は v1 で `"unavailable"`（将来 `"building"` / `"ready"`）。
- `items` の各項目は Content ID の16進を表す `id` と、`fields` を持つ。`fields` は要求した欄と同じ順で、各要素は `field`・`matched`・`excerpt` を持つ。`field` は `{"type":"body"}` または `{"type":"attribute","namespace":"...","key":"..."}`。`matched` はその欄で1語以上一致したか、`excerpt` は一致箇所の周辺または一致しない欄の先頭の可視テキストで、可視の文字列値が無ければ `null`、空文字の値は空文字。`excerpt` は160文字を上限とし、切り詰めた側に省略記号を付ける。

```json
{
  "items": [
    {
      "id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
      "fields": [
        {"field": {"type": "attribute", "namespace": "wiki", "key": "title"}, "matched": true, "excerpt": "Alpha Page"},
        {"field": {"type": "body"}, "matched": false, "excerpt": "alpha in body"}
      ]
    }
  ],
  "next": null,
  "source": "node",
  "coverage": "all",
  "semantic": "unavailable"
}
```

- 開始時に一致集合と順位を固定する。各ページは取得時の資格情報で `Read<Filter>` と可視状態を再検査し、権限外・削除済みになった項目を飛ばすため空のページでも `next` があれば続きがある。`matched` と `excerpt` は送信時の可視状態から作る。
- アプリごとに固定結果を同時に64件、保持する結果を合計100万件まで保持し、上限超過は HTTP 429 `search_capacity`（ノード全体の上限はアプリ数×この値。AU-29）。候補検証の作業量が上限を超えた場合は HTTP 429 `search_too_broad`。全文索引を利用できない場合は HTTP 503 `search_unavailable`。期限切れの固定結果は新しい検索の開始時に削除する。応答サイズを事前に見積もってページを切り、1件自体が上限を超える場合は HTTP 413 `response_too_large`。
- 検索は読取り専用で編集トークンを返さない。`x-harmion-edit-tokens` と `x-harmion-edit-token-format` の値は検索応答に適用しないが、HTTP 入口で共通に行うヘッダー形式の検証（不正な値や重複ヘッダーは400）は受ける。
- 候補生成はノードの SQLite FTS5 n-gram 転置索引で行い、`search` は検索語・セッションを DB に保存しない。索引の詳細と再構築は [search.md](search.md#5-索引) を参照。
- `capabilities` は `search: true`、`search_max_page_items`、`search_ttl_seconds`、`search_max_active`、`search_max_results`、`search_max_fields`、`search_max_terms`、`search_max_text_bytes` を返す。

### 購読

subscribeには条件を渡す。初期版は条件に一致する集合を購読し、order_byや上位N件の維持は含めない。SDK・アプリ側で並べ替えと表示件数を扱う。

| 通知 | 意味 |
|---|---|
| snapshot_begin | 購読IDと初期取得開始 |
| snapshot_chunk | 固定スナップショットのContent群 |
| snapshot_end | 初期取得完了と再開カーソル |
| changes | upsert/removeのまとまりと再開カーソル |
| reset_required | 続きから追いつけないため初期取得を要求 |

初期スナップショットの基準点と以後の変更追跡を欠落なく接続する。初期取得中の更新はsnapshot_end後に反映する。初期キャッシュは完了まで仮状態と識別し、途中で切断した場合は初期版では取り直す。

upsertは通常取得と同じContentスナップショットで置き換える。removeは以前見えていたIDだけを渡し、削除・条件不一致・権限外の詳細や非公開内容は渡さない。短時間の途中更新は集約でき、通知は重複し得る。古い通知で状態を巻き戻さない順序情報を付ける。

SDKは通知を適用してから対応カーソルを保存する。購読キャッシュの編集トークンが更新されても、開いている編集画面の編集元は変えない。

再開カーソルはノード・アプリ・条件・購読世代に結び付く不透明値とし、ノード間同期ログ番号と分ける。resumeは最後に適用したカーソルを受け取り、必要な状態が残っていれば再開する。再起動・期限・保持上限等で継続できなければreset_requiredを返す。遅い購読者の通知を無制限に溜めない。

送信時にも認可する。kind変更による権限外はremove、grant変更は購読の再取得、資格情報失効は購読終了と再認証要求で扱う。固定スナップショットも開始時の権限を永久保持せず、送信キューの古い本文を権限外になった後に送らない。

#### ネイティブの Subscribe

- `POST /app/v1/subscribe` は、ページ候補数32の HQU v1 開始要求を受け取り、`snapshot_begin` を返す。開始時に固定結果と、変更追跡を開始する位置を同じトランザクションで取得する。
- `POST /app/v1/resume` の本文は購読 ID の32バイトと、直前に適用したカーソルの32バイトを順に並べる。JSON 応答の `type` に通知名が入り、購読 ID、カーソル、Content ID は16進。初回は `snapshot_chunk` の `items` を受け取り、`snapshot_end` 後に通常のキャッシュとして使える。
- 変更通知は `changes` の `upserts`、`removes`、`sequence`、`cursor` で表す。順序番号は購読内で増加する符号なし整数を10進文字列で表す。同じ購読の `resume` は直列に呼び出し、受け取った変更を適用してから次のカーソルを使う。応答を失った場合は、最後に適用したカーソルから最新状態を取り直せる。
- 変更がなければ最大20秒待つ。待機枠が埋まっている場合や期限までに変更がない場合は `idle` を返す。要求ヘッダー `x-harmion-resume-wait: none` を付けると、変更がないことを確認した時点で待たずに `idle` を返す。省略または `wait` は従来どおり最大20秒待つ。値は `none` または `wait`（既定）で、重複ヘッダー・不正値は HTTP 400。待機だけを切り替え、認証・カーソル・grant・失効の検査と、未配信の変更・`snapshot_chunk`・`snapshot_end` を即座に返す挙動は同じ。`POST /app/v1/unsubscribe` は購読 ID の32バイトを受け取り、呼び出し元の購読を終了する。
- 購読の状態はノードプロセス内に保持する。再起動、期限経過、grantの変更、保持範囲を外れたカーソルでは `reset_required`。資格情報の失効は HTTP 401。初回取得の期限と完了後の無通信期限は最大5分。アプリごとに同時購読16、購読ごとの可視 Content 10万、ノードの変更履歴4096件が上限（ノード全体の同時購読数はアプリ数×16。AU-29）。
- Rust SDK は `subscribe`、`subscription_next`、`unsubscribe` を提供する。初回取得中のキャッシュは仮状態として保持し、完了時に公開する。`checkpoint` は適用済みのカーソルとキャッシュを一緒に取得する。初回取得中に通信が失敗・中断した場合は、新しい購読で取り直す。[SDKの購読](../../crates/client/src/subscription.rs)
- Rust SDK の永続キャッシュは、認可主体と購読条件ごとに最後の完全な `snapshot_end` と適用済みカーソルを一体で保存する。再開は保存したカーソルを使い、保存チェックポイント復元後の初回確認だけ `x-harmion-resume-wait: none` で即座に確認し、以後は通常の待機を使う。`reset_required` の間は以前の完全な集合を残したまま新規取得を仮状態で組み立てる。初期取得の中断では保存済み集合を置き換えない。Android SDK は `cacheOpen`、`cacheSubscribe`、`cacheNext`、`cacheClose` を通じてアプリの `noBackupFilesDir` と現在の認可主体を渡し、保存済み・未取得・取得済み0件を区別して公開する。[永続キャッシュ](../../crates/client/src/subscription_cache.rs)・[Android SDK](../../android/sdk/src/main/java/org/harmion/sdk/Session.kt)

## 4. その他のAPI

### ノードの状態指標

管理プレーンの `metrics` は本文なしで呼び、所有者権限を必要とする。Content の総数 `contents`、表示中の数 `visible_contents`、受理済み更新数 `accepted_updates`、更新レコードのバイト合計 `record_bytes`、期限内かつ失効していないアプリ登録数 `active_apps` を返す。数は精度を保つため10進文字列。ノードの同一トランザクションで集計し、DB の余白・索引サイズやプロセスの CPU・メモリ使用量は集計範囲外。

### 所有者承認（owner-*）

ノードの所有者ポリシーが`enforce=1`のとき、R2（grant変更、参加・退役、接続・Provider承認、OAuth認可、Export、所有者credential管理）はノードが発行したchallengeに対するSSH署名（SSHSIG、namespace `harmion-owner`）を要求する。管理プレーンの接続自体は OS の UDS peer credential または SSH ログインで認証される。`admin.secret` は廃止し、管理資格情報としてもApp API資格情報としても存在しない。詳細な設計と脅威モデルは[所有者認証・承認の改善案](owner-auth.md)、実装は[owner.rs](../../crates/node/src/owner.rs)。

| 操作 | クラス | 内容 |
|---|---|---|
| `owner-status` | 管理・読み取り | credential一覧、enforce、回復コードの有無、直近の監査と、その範囲のチェーン整合性 |
| `owner-challenge` | 管理・読み取り | `{operation,target,args_sha256,session}`を受け、`{challenge,statement,expires_at}`を返す。operationはR2のみ |
| `owner-enroll` | 管理 → R2 | enforce=0 かつ credential が0件のときだけ管理プレーン/Android in-processからの初回登録（assertionなし）。credential が1件以上なら R2 として既存assertion必須。restore 後（enforce=1・credential 0件）は offline 再登録専用で、管理プレーンからの初回登録は拒否する |
| `owner-revoke` | R2 | credentialを失効。最後のcredentialは回復コード必須 |
| `owner-recover` | 管理 | 回復コードと新しいSSH公開鍵で全credentialを置き換える。assertionは要求しない |
| `owner-rotate-recovery` | R2 | 既存assertionで回復コードを再発行し、旧コードを失効させる |
| `owner-enforce` | R2 | enforceの切り替え。既存assertion必須 |

R2 要求は管理プレーンのフレームの `challenge`（hex32）と `signature`（base64url の SSHSIG PEM）フィールドに署名を載せる。署名は challenge 発行時の `statement`（canonical bytes）に対して行う。旧 `X-Harmion-Owner-Challenge` / `X-Harmion-Owner-Signature` HTTP ヘッダー経路は削除した。

statement は `HOA1\0` に続けて `cluster`、`node`、`operation`、`target`、`args_sha256`、`session`、`challenge`、`issued_at`、`expires_at` を固定形式で並べる。`args_sha256` は要求本文の SHA-256 で、認可 transaction が再計算する。challenge は120秒で失効し、一度だけ使用できる。R2 の認可は操作本体と別 transaction で消費・監査し、成功時は `owner_audit` へハッシュチェーン付きで記録する。

最初の credential は App API ではなく、enforce=0 かつ credential が0件のときだけ管理プレーンまたは Android の in-process 管理プレーンから `owner-enroll` を呼ぶ（または daemon 停止中の host 専用 `harmiond owner-enroll --ssh-key PATH`）。バックアップからの restore 後は enforce=1 かつ credential 0件になるため、管理プレーンからの bootstrap はできず offline の再登録専用になる。App API からは所有者鍵を登録できない。2つ目以降は管理プレーンの `owner-enroll` を既存所有者の R2 承認付きで呼ぶ。

エラーは、assertionなし/不一致がHTTP 403 `owner_assertion_required`・`owner_assertion_invalid`、challenge期限切れが410 `owner_challenge_expired`、使用済みが409 `owner_challenge_used`、回復コード不一致が403 `owner_recovery_invalid`、保留challenge過多が429 `owner_capacity`、`ssh-keygen`不在が503 `owner_verifier_unavailable`。

### ローカル接続認可（旧管理Web・ブラウザOAuthは廃止）

ブラウザリダイレクト、PKCE challenge、loopback callback、OAuth origin、管理用 loopback HTTPS/CA、管理 Web アプリは削除した。接続の状態機械（要求 → 所有者承認 → 単回 code → access/refresh → 回転・再利用検出・期限・失効）は保持し、入口をローカル App API の UDS HTTP と所有者管理プレーンに置く。

1. アプリは App API の `connect-start` に version 3 offer（アプリ名、`read`/`write`/`provide_patterns`/`call_patterns`、任意の `providers: Vec<ProviderManifest>` と `provider_replace`）を送る。App API は `connection_id` と `request_secret` を返す（redirect_uri/web_origin/PKCE/state はない）。
2. 所有者は管理 TUI (`harmion tui`) または管理 CLI の `connect list` / `connect approve` で要求を確認・承認/拒否する。承認は所有者プリンシパルで実行される。
3. アプリは `request_secret` を付けて `connect-status` を確認し、承認後に `connect-complete` を呼ぶ。応答は `code`、`client_id`、`provider`/`providers` であり、access/refresh token は直接返さない。アプリは同じ `request_secret` で `connect-cancel` を呼び、pending の要求だけを取り下げられる。
4. アプリは App API のローカル token endpoint `POST /app/v1/oauth-token` に JSON で `grant_type`、`client_id`、`code`（または `refresh_token`）を送り、access/refresh token と期限・scope を得る。code は60秒・単回。refresh は回転し、消費済み refresh token は一切再受理しない。再提示されたら token family 全体を即時失効させる。クライアントは消費済み token を自動再送しない。
5. access token は App API の `Authorization: Bearer` に使う。grant 変更・アプリ失効・Provider 承認は管理プレーンの所有者操作で行う。アプリ自身は `revoke-self` で自分の grant/OAuth 系列を失効できる。

`connect-approve` で既存占有名を置換するときは `replace: true` と `expected_manifest_digests`（`name -> manifest_digest`）を送る。指定時は置換対象名の欠落も含めて照合し、不一致は 409 `interpreter_mismatch` になる。`providers` は最大16件、offer 本文は 512 KiB 以下、`write` の省略は書き込み権限なしとして扱う（詳細は [Interpreter v2 §7](../../contracts/interpreter-v2.md#7-統合接続connect-start-version-3)）。

### 旧管理 Web アプリの記録（廃止）

`harmion-peer:v1:z:BASE64URL` の Peer 接続コードと `harmion-app:v1:BASE64URL` / `harmion-auth:v1:REQUEST_ID` / `oauth-preview` は旧管理 Web 用の入力形式であり、現行の管理プレーン/CLI/TUI は使用しない。管理 UI の画面・ブラウザセッション・起動端末確認も [node-management.md](node-management.md) に従い削除した。

### Worker向けprovisioning manifest

管理プレーンの `provision-manifest` は、所有者がすでに承認済みでActiveな SignedHttps Peer の v4 登録JSONを本文に指定して呼ぶ。App API の `provision-manifest` は削除した。応答は Worker の `/provision` にそのまま渡せる JSON で、`own`（対象のmember）、`root`（クラスタanchorの証明書、16進）、`evidence`（anchorから対象までのAdmit証明書列、root-first、16進の配列）、`contacts`（現在Activeな他のmember）を含む。秘密は含まない。

対象が未承認・未Active・別identityの場合は発行しない。権限不足は HTTP 403、資格情報の失効は HTTP 401。CLI は `harmion peer provision-manifest <登録JSONファイル|harmion-peer:v1:z:コード> [--out PATH]` で、`--out` を省略すると標準出力へ返す。承認（`peer approve`）の後に実行し、得たJSONを `/provision` のbootstrap要求へ渡す。再適用の冪等性と競合拒否は `/provision` 側の契約に従う。

管理プレーンの `capabilities` は `merge-plan`・`provision-manifest` 等の対応操作と上限、購読・進捗通知・キャンセル対応（`management_subscriptions`・`management_progress`・`management_cancel`）を返す。App API の `capabilities` はアプリ向け対応操作・上限を返し、`permissions` は自分の grant を返す。

### 所有者向け同期状態・更新の受領確認

管理プレーンの `sync-status` は、本文なしでノード全体の状態、または32バイトの更新 ID を本文に指定してその更新の受領確認を取得する。App API の `sync-status` は削除した。Content ID ではなく、保存結果の `update_id` を指定する。所有者専用の管理操作であり、一般アプリへのPeer情報公開や保存結果単位の公開権限は導入しない。権限不足は HTTP 403、失効・期限切れ資格情報は HTTP 401、未知の更新 ID は HTTP 404、不正な本文長は HTTP 400。

- 応答は `node`、`local_epoch`、`local_high`、指定した `update`（未指定は `null`）、既知のPeerごとの `peers`。IDとepochは16進、件数・位置・UTCマイクロ秒の時刻は10進文字列。
- 各Peerは `node`、`retired`、`last_success_at`、`last_failure`、`local_epoch`、`acknowledged_through`、`remote_epoch`、`remote_high`、`received_through`、`unconfirmed_local`、`update_confirmed` を持つ。`retired` は保存されたPeerの退役フラグであり、参加状態の全情報や現在の到達性ではない。保留等の参加状態は `members` で確認する。
- 自発同期の固定highラウンドが完了したときに、認証済み相手のCursor／ACKが示した自分のログ受領位置と、相手ログの取得位置を保存する。`last_success_at` はその確認時刻。移行前、未同期、異なる自分のログepochの観測は受領証拠にしない。受信側として同期しただけでは、相手による自分のログの受領位置を推測しない。
- `update_confirmed: true` は、指定更新の自分のログ位置まで、そのPeerが永続受理したことを最後の成功ラウンドで確認できた、という意味。`false` は確認位置が足りないこと、`null` は更新未指定または有効な観測がないこと。`false`／`null` は未受領の証明ではない。中継経由での受領やACK喪失があり得る。
- `unconfirmed_local` は確認位置より後にある自分の受理済み更新の件数。ログには中継更新も入り、欠番もあり得るため、ログ位置の差ではなく件数を数える。実際の未配達数ではない。初回同期やpullでラウンド開始後に増えた更新は、成功したラウンドの直後でも未確認になり得る。
- 最新の自発同期が失敗した場合、`last_failure` に `attempted_at`（失敗を記録した時刻）と限定された `code` を残す。過去の成功観測は消さない。次の成功で `last_failure` を消す。時刻の大小で成否を決めないため、時計が戻っても最新の完了結果を区別できる。
- `code` は `transport_error`、`capacity`、`timeout`、`invalid_response`、`record_rejected`、`peer_retired`、`membership_conflict`、`unauthenticated`、`identity_mismatch`、`storage_error`、`sync_error`。資格情報、本文、接続先、外部由来のエラーメッセージは保存・公開しない。
- 取得はローカル状態を読み、ネットワーク接続や同期を起こさない。手動・自動の自発同期が観測を更新する。途中失敗したラウンドの一部ACKは初版では新しい成功観測にしない。観測のDB保存要求を出す前のキャンセルや、保存がコミットされない終了・保存失敗では以前の観測が残る。DB workerへ保存を依頼した後は、呼出し元がキャンセルされても保存が完了し得る。その場合も実際の保存完了まで同一Peerの自発同期を直列化し、古い結果が新しい試行を上書きしない。受領済みの更新や受信cursorを取り消す処理ではない。
- 観測はSQLite schema v10で保持し再起動後も取得できる。バックアップを新しい Node ID で復元したノードには引き継がない。過去の受領確認は現在オンラインであること、第三ノードへの伝播、将来のバックアップ耐久性、クラスタ全体の最新性を保証しない。何台で保存完了とするかというポリシーも追加しない。

Rust SDK は型付き `Client::sync_status(Option<UpdateId>)`、CLI は `sync status [--update UPDATE_ID]` を提供する。ローカル保存成功のreceiptとは独立した照会とする。

### 同期フロンティア

`POST /app/v1/frontier` は現時点のコミット済み受理ログ位置を不透明な144桁16進トークンで返し、`POST /app/v1/frontier-wait` はその位置までローカルが追いつくまで最大30秒待つ。いずれも Read を1つ以上持つアプリ資格情報で利用でき、新しい権限は追加しない。自ノードの旧 epoch は HTTP 409 `frontier_epoch_mismatch`、未知・退役 Peer は HTTP 404 `not_found`、待機上限超過は HTTP 429 `frontier_capacity` を返す。応答と詳細な受理条件は [frontier-api.md](frontier-api.md) を参照。

Rust SDK は `Client::frontier()` と `Client::frontier_wait(&Frontier, Option<u64>)` を提供する。待機の `timeout_ms` 省略は10秒、`Some(0)` は即時確認、上限は30秒。結果は `FrontierWait::ACCEPTED` または `FrontierWait::TIMED_OUT` で、トークンは `harmion_client::Frontier`（protocol の `frontier::Frontier`）として扱う。

### Rust SDKのエラーと型付きビュー

非200の App API 応答は `Error::Api(ApiError)` として保持する。`ApiError` は HTTP ステータス、本文の `error` コード（既知コードは `ApiErrorCode`、未知は `ApiErrorCode::Other(String)`）、一括保存の `index`、応答本文のバイト列を持つ。`Error::status()`・`Error::api_code()`・`ApiError::json()` で検査でき、`Error::Http(u16)` のように本文のコードを失わない。

`Client::get_view` と `Client::get_view_read_only` は protocol の `ReadView`、`Client::save_result` は `SaveResult`、`Client::query_views*` は `ViewPage` を返す。`Client::conflicts` と `Client::inspect` は `ConflictView` を返す。`ReadView` で省略された `edit_token` は `EditToken::none()`、旧ノードが返さない `body_update_id` は `None` になり、保存 receipt の `view_error`・`conflicts_omitted` も保持する。既存の `call`・`get`・`save`・`query` は JSON をそのまま返す経路として残る。

ネイティブの管理者は `POST /app/v1/export` で固定時点の本文、属性・kind、競合候補、削除記録を取得できる。転送形式とCLI出力は [Export v1](../../contracts/export-v1.md) を参照。

## 5. Interpreter

Interpreter は呼び出し元が計算パラメータ `input` だけを渡す読み取り専用のケイパビリティ契約である。呼び出し元が Content や編集トークンを押し込む方式ではなく、Provider が登録元アプリ自身の資格情報と `Read<Filter>` で必要な Content を読むか、自前の索引を使う。ノードは `provide_patterns` / `call_patterns`、`reads ⊆ Read<Filter>`、登録状態を検査し、Content のスナップショットや Read 権限を呼び出しで移さない。ノードは Query/Subscribe を暗黙に実行しない。提供元と呼び出し元の契約・型定義・エラー詳細は[Interpreter v2](../../contracts/interpreter-v2.md)に定める。

nativeのApp APIは次の操作を提供する。ローカルアプリはUDS上のHTTPを使い、Android SDKアプリだけは別UID制約のため暫定で証明書固定のloopback HTTPSを使う。Interpreter操作はアプリ資格情報を必要とし、統合接続の開始・状態・完了だけは要求secretを資格情報とする。`interpreter-approve` は管理プレーンの所有者操作へ移した。

| 操作 | 権限 | 本文と応答 |
|---|---|---|
| `interpreter-list` | 認証済み | 本文なし。可視範囲の `approved` 登録と自分の全状態の登録を、`watch_epoch`・`sequence`・`providers` のスナップショットで返す。`owner_app_name` は OAuth クライアントを持たないアプリでは `null` になる。 |
| `interpreter-describe` | 認証済み | `{"provider_id":"hex"}` または `{"name":"..."}`。一覧項目に加え `input_schema`・`output_schema`・`examples`・`runtime`・`approved_at` を返す。 |
| `interpreter-register` | `provide_patterns` 一致、`reads ⊆ Read<Filter>` | v2 manifest JSON。`provider_id`・`manifest_digest`・`status` を返す。未占有・自己更新は即時 `approved`、他アプリ占有名や有効な tombstone 名は `pending`。 |
| `interpreter-unregister` | 登録元アプリ自身 | `{"provider_id":"hex"}`。自分の `approved`/`pending` 登録を `unregistered` にし、attach 済みセッションへ個別 detach を送る。 |
| `interpreter-watch` | 認証済み | `{"watch_epoch":"hex","since_sequence":"N","wait_ms":20000}`。可視範囲の変更だけを通知し、ノード再起動後は `reset_required` を返す。 |
| `interpreter-call` | `call_patterns` 一致 | `provider` 名、任意の `provider_id`/`manifest_digest` ピン留め、`input`、`timeout_ms`、`no_cache`、任意の `invocation_id`。本文は 320 KiB、`input` は 256 KiB・深さ128・要素32,768以下。成功時は `invocation_id`・`provider_id`・`manifest_digest`・`status`・`data`・`displays[]`・`partial`・`watermark`。 |
| `interpreter-cancel` | 呼び出し開始アプリ自身 | `{"invocation_id":"hex"}`。Provider へキャンセルを通知し、待機中の呼び出しを 409 `interpreter_cancelled` で終了する。 |

`displays[]` は最大16件で、許可するのは `text/plain`・`text/markdown`（`text`）と `image/png`・`image/jpeg`・`image/webp`（`encoding:"base64"` と `data`、任意の `alt`）だけである。`data` は必須で機械消費用、`displays` は人間向け表示用であり、省略時は空配列として扱う。`no_cache` は Provider 内部メモ化を迂回するヒントであり、最新状態への同期保証ではない。ピン留めした登録が変わった場合は 409 `interpreter_mismatch` を返すので、クライアントは `describe` を再取得して新しい `(provider_id, manifest_digest)` で呼び直す。

Provider は App API（ローカルは HTTP over UDS、Android SDK は暫定 pinned loopback HTTPS）の `GET /provider/v2/connect` へアプリ資格情報付きの WebSocket を開く。1本の接続で複数の `provider_id` を `interpreter.attach` / `interpreter.detach` により多重化し、attach は `manifest_digest` も照合する。ノードは `provide_patterns`・`reads ⊆ Read<Filter>`・承認状態を DB で再検査する。呼び出しはノード発行の `call_id` と `deadline_ms` で送り、256 KiB を超える応答は `interpreter.result.*` のチャンクで受け取る。`displays` の許可外 media type や 32 MiB 超の応答は 502 `interpreter_invalid_response` になる。ノードは20秒ごとに Ping を送り、10秒以内に Pong が返らないセッションを閉じる。

`ProviderManifest` は `contract_version: 2`、階層名、`title`/`description`、`reads`、入出力 JSON Schema、任意の `examples`・`max_concurrency`・`runtime` を持ち、`manifest_digest` は正規化 JSON の SHA-256 で算出される。`default_timeout_ms` は manifest に持たず、タイムアウトは呼び出しごとの `timeout_ms`（100〜120,000 ms、既定10,000 ms）で指定する。

上限はノード全体32件・アプリごと8件・Provider ごと `min(max_concurrency, 32)`（既定8件）、WS フレーム 1 MiB、応答受信・組立バッファ合計 64 MiB。未接続・セッション消失は 503 `interpreter_unavailable`、タイムアウトは 504 `interpreter_timeout`、キャンセルは 409 `interpreter_cancelled`、容量超過は 429 `interpreter_capacity`、入力超過は 413 `interpreter_input_too_large`、バッファ超過は 503 `interpreter_buffer_exhausted`。Provider のアプリケーションエラーは 200 で `status:"error"` を返す。呼び出しは冪等ではなく、request receipt はない。capabilities は `interpreter: true`、契約バージョン、同時実行・サイズ上限、呼び出し既定値 `interpreter_default_timeout_ms` を返す（manifest のフィールドではない）。

grant JSON は `read`・`write`・`provide_patterns`・`call_patterns` で構成する（`write` は省略可）。`provide_patterns` / `call_patterns` は個別名・名前空間全称（`wiki/*`）・全体全称（`*`）のパターン配列で、Read/Write を含意しない。一致する未占有名は即時 `approved`、grant から外れた登録は `superseded` になる。Wildcard は将来追加・更新される名前への委譲として CLI/TUI と Android の承認画面に明示する。所有者の管理権限はアプリ grant に含めず、`provide`・`call`・`provide_names` の boolean/名前リストは v2 で存在しない。

Rust SDK は `Client::interpreter_list`・`interpreter_describe`・`interpreter_register`・`interpreter_unregister`・`interpreter_watch`・`interpreter_call`・`interpreter_cancel` と、Provider 用の `ProviderClient`（v2 の attach/detach・多重化呼び出し・キャンセル）を提供する。App API は管理プレーンの承認・失効を提供しないため、SDK の `interpreter-approve` / `interpreter-revoke` 相当は管理プレーン/TUI が行う。CLI は管理プレーン経由で `interpreter list`・`describe`・`approve --expected-manifest-digest DIGEST [--replace]`・`revoke PROVIDER_ID`、通常の App 資格情報を使う操作として `--app-token-file` 付きで `interpreter register`・`unregister`・`call`・`cancel` を提供する。`connect approve` は `--replace` と `--expected-manifest-digest NAME=DIGEST`（反復可、省略時は現在値を取得）を受け付ける。`admin.secret` による暗黙の管理者資格情報は持たない。

### 統合接続

アプリの初回接続とProvider登録を、所有者の1回の承認にまとめる。詳細なJSONとエラーは[Interpreter v2 §7](../../contracts/interpreter-v2.md#7-統合接続connect-start-version-3)に定める。nativeのApp APIでは`connect-start`・`connect-status`・`connect-cancel`・`connect-complete`をアプリ資格情報なしで呼べる。要求secretが状態・完了・取り下げを認可する。`connect-list`・`connect-approve`は所有者管理プレーンの操作。

1. アプリが `connect-start` へ version 3 offer（アプリ名、`read`/`write`/`provide_patterns`/`call_patterns`、任意の `providers: Vec<ProviderManifest>`、`provider_replace`）を送る。`providers` は最大16件、offer 全体は 512 KiB 以下。loopback callback、`web_origin`、PKCE challenge、state はない。応答の `connection_id` と `request_secret` を保持する。
2. 所有者は管理 TUI の承認受信箱または管理 CLI で内容を確認し、承認・拒否する。承認は OAuth クライアント/アプリの grant 確定、Provider 登録・承認を1つの DB transaction で行う。既存占有名の置換は所有者が明示的に選び、`expected_manifest_digests` で対象 manifest の digest を固定する（欠落・不一致は 409 `interpreter_mismatch`）。
3. アプリは `request_secret` を付けて `connect-status` をポーリングする。承認後、`connect-complete` へ `request_secret` を付けて呼び、単回の `code`、`client_id`、`provider`/`providers` を受け取る。同じ要求の再送は60秒間同じ応答を返す（プロセス内キャッシュ）。60秒経過後やノード再起動後は要求を作り直す。アプリは `request_secret` を付けた `connect-cancel` で pending の要求を取り下げられる。
4. アプリは同じ App API の `POST /app/v1/oauth-token` で `code` を access/refresh token へ交換する。以後の保存・取得・Interpreter 呼び出しは access token を使う。

## 6. 接続認可とトークン

各ノードはローカルアプリを単回接続コードとローカル token endpoint で認可する。登録・grant・コード・トークンは発行ノードに保存し、管理操作は所有者専用の管理プレーンで行う。ブラウザOAuth（登録・認可エンドポイント・PKCE・redirect URI・専用CA/HTTPS origin）は削除した。

### トークン

アクセスコードは60秒・単回。access tokenは最長10分、refresh tokenの系列は初回発行から最長30日。token endpoint `POST /app/v1/oauth-token` はJSONで `grant_type=authorization_code`（`client_id`、`code`）または `grant_type=refresh_token`（`client_id`、`refresh_token`）を受け取る。応答は `token_type=Bearer`、`access_token`、`refresh_token`、`expires_in`（秒）、`scope`、`client_id`。

refresh tokenは使用のたびに回転し、消費済みrefresh tokenは一切再受理しない。消費済みrefresh tokenの再提示は再利用とみなし、その系列（token family）のaccess tokenとrefresh tokenを即時失効させる。クライアントは消費済みtokenを自動再送しない。有効期限内の消費済みコードの再送も、そのコードが発行した系列を失効させる。消費、ローテーション、再利用時の失効は発行ノードのDBトランザクションで処理する。App APIとSubscribeは資格情報の期限と現在のgrantを検査する。

grant は読み取り/書き込みの対象 kind（`read` / `write`、`write` は省略可）と、`provide_patterns` / `call_patterns` で構成する。所有者は管理プレーンの `change-grants` で縮小・失効・失効復帰（grant 変更は R2 所有者署名）を行える。一般アプリは本文なしの `revoke-self` で自分の grant と OAuth 系列を失効できる。bootstrap admin app と `admin.secret` は廃止し、管理プレーンの `apps` に内部管理アプリは現れない。旧 admin app 行は起動時に失効・grant 初期化され、再起動しても復活しない。grant の拡大には改めて所有者の承認を要する。

### ローカル構成とAndroid例外

Linux/macOSのネイティブアプリは UDS 上の HTTP `POST /app/v1/{operation}` を `Authorization: Bearer` で呼ぶ。Android SDK アプリはノードアプリと別UIDでそのUDSに到達できないため、Binder FDブリッジを実装するまで証明書固定の loopback HTTPS データプレーンを暫定維持する（管理プレーンは in-process JNI）。この例外は [node-management.md](node-management.md) §5.2/§5.4 に記録する。アプリはトークンをOSで保護し、URLやログへ載せない。同じOSユーザーとして動くプログラムは所有者と同じ信頼境界にある。

## 一括保存

C-8 の受付ノード側は共通の native HTTPS App API に実装済み。Rust SDK・Android SDK、Mote HUD・Android、Folio Android が利用する。同じアプリが一つの受付ノードに `POST /app/v1/save-batch` を送る。`capabilities.save_batch_v1` が true の場合に利用する。欠落時は未対応を返し、単件への分割送信はしない。

### 要求と結果

本文は magic `48 42 53 00`、u32 version=1、32バイトの request_id、u32 件数、入力順の操作列。整数はビッグエンディアン。各操作は u32 バイト長と、その長さのペイロード。ペイロードは u32 HRQ version と [HRQ](../../contracts/app-save-v1.md) の content_id 以降を連結する。内側の request_id は持たない。固定 ID の Create、元の編集トークンによる Edit・Delete を許す。1〜128件、本文全体で1 MiB以下。重複 Content ID、不正な長さ、非 canonical な操作、未対応コマンド、余分な末尾を拒否する。同じ Content の変更項目は送信前に一つにまとめる。

成功は HTTP 200 と `{"saved":true,"results":[{"update_id":"…","edit_token":"…"}]}`。結果の順序・件数は入力に一致する。ID と結果トークンの表現・basis は単件保存と同じ。失敗は `{"error":"…","index":1}` の形で最初に拒否した操作の0始まり位置を返す。認証・要求全体・ストレージの失敗では index を省く。形式違反は400、サイズ超過は413、競合は409。生成された更新レコードが1 MiBを超えた場合は413 `record_too_large` と操作位置を返す。一括保存で読み込む既存履歴は合計64 MiBまでとし、超過した操作で413を返して全却下する。その他は単件のステータスと開示規則に従う。

### 確定・競合・再送

- 全件を一つの書込みトランザクションで評価する。現在の資格情報と Write を Create は作成後、Edit は変更前後、Delete は削除前について検査する（C-7）。
- D-18 に従い、有効な古い編集元は通常の因果規則で仮適用する。対象 Content の結果に項目競合または削除競合が残れば `409 batch_conflict` で全却下。別項目への並行編集を競合なく合成できれば受理する。非公開の競合候補や値は返さない。
- レコード、投影、受理ログ、結果トークン、一括 receipt を一緒にコミットする。一件でも失敗すれば全て取り消し、通知を出さない。受付ノードの一回のスナップショットでは全件の前か後が見える。他ノードへの同期と購読イベントの配送は Content 単位でよい。
- receipt は単件と共通の (app_id, request_id) で引き、要求種別と本文全体で同一性を判定する。保持中の並行送信・再送は再認証の上で元の結果列を返す。異なる本文・順序・種別での ID 再利用は拒否する。保持・回収は単件と同じ。応答喪失時は SDK が要求全体と下書きを「結果不明」として保持し、自動再送しない。

### 受け入れ条件

1. W-10 では入力本文から全 snippet の ID と変換済み本文を先に組み立てる。フェンス2個なら snippet 作成2件＋親編集1件を一回の保存要求で送る。親本文の先行保存はしない。拒否時は元の下書きが残り、新規 snippet は0件。
2. 2件目の権限不足、期限切れトークン、競合の各ケースで更新・通知は0件。変更前だけが Write の範囲外となる編集も全却下する。
3. コミット直前の異常終了では再起動後に全件未反映、直後では全件と receipt が残る。同一要求の同時送信と応答喪失後の明示的再送で、receipt 保持中は同じ結果列を返し、ログが増えない。

## 画像原本の登録・保存・取得

native と Android のローカル App API は次の POST を提供する。数値はビッグエンディアン。Android SDK は `prepareOriginal`、`saveOriginals`、`readOriginal` で扱う。

- `original-prepare` は Content ID（32バイト）、ファイル名と MIME 型の UTF-8 バイト長（各 u16）、両文字列、原本の順に受け取る。原本は最大10 MiB。原本を格納し、画像用 Content の作成要求を16進の `descriptor` として返す。Folio の画像は `wiki` と `attachment` に所属する。
- `original-commit` は descriptor 数（u16、1〜128）、各 descriptor のバイト長（u32）とデコード済みバイト列、最後に Content 作成・編集の通常の保存要求を受け取る。受信ノードは原本の存在・長さ・hash・Content ID との対応を確認し、参照元 Content の作成・編集と画像 Content の作成を一つのトランザクションで保存する。原本が未着の場合やページ編集で競合が残る場合は全体を取り消す。再送時は同じページ要求と同じ descriptor 集合を使う。
- `original-open` は Content ID（32バイト）を受け取り、閲覧可能な Content が指定する原本を `application/octet-stream` で返す。参照先がない、不可視、未到着の場合は404。ノードは画像をデコードしない。
