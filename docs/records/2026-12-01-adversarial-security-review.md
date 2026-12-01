# Harmion の敵対的セキュリティ・堅牢性レビュー（2026-12-01）

状態: 記録
対象: core（node / protocol / domain / store-sqlite / local / runtime / client / net-native）、harmiond（daemon / admin / runtime）、Cloudflare Worker / Durable Object、Android node（crates/android / client-ffi / android のアプリと SDK）
最終更新: 2026-12-01
正となる実装: レビュー時点の作業ツリー（`8f764bf` + 未コミット差分）。指摘箇所は本文の各節に示す。

## 1. 方法と範囲

- 4領域を5系統（core 認証・暗号、core 保存・通信、harmiond、Worker、Android）に分けて並行に読み、High 以上は原典で再確認した。
- 静的なコード読解と grep が主。攻撃の実行、負荷試験、実 Cloudflare への攻撃はしていない。
- 行番号はレビュー時点の現ファイル。未コミット差分（`application.rs`、`query.rs`、`app_view.rs`、`export.rs`、`domain`、Android 各所）も反映している。
- 既知の残件は [implementation-review.md](implementation-review.md) の R64・R67・R68 を基準にし、再報告ではなく「悪化・未修正・解消」を評価した。
- 依存関係は `cargo audit --no-fetch` で確認した。脆弱性は無く、`paste` の unmaintained 警告1件のみ。

## 2. 結論

- **Critical 0。** ただし H-01 は前提（victim の `client_id` と登録 path の把握）が揃えば Critical 相当。
- **High 5 / Medium 15 / Low 24。**
- 設計の芯は強い。owner の SSHSIG、Peer v2 の challenge/replay、pinned TLS の leaf 完全一致、Worker の fail-closed、`ProtectedDir` の `O_NOFOLLOW` と `nlink==1`、OAuth の PKCE と refresh 回転は、読む限り破れていない。
- 弱点は次の類型に集中する。
  1. 認証前の資源消費（loopback と公開 Worker の両方）
  2. 上限判定より先の実体化（Interpreter、Provider キュー、Worker body）
  3. OAuth redirect の完全一致違反
  4. 容量予算の算術が合っていない（60回/分 > 32枠）
  5. 秘密の副次経路（監査ログ、argv、バックアップ）

## 3. High

### H-01 [High][core] OAuth の `redirect_uri` 比較がポートを無視し、認可コードを任意のローカルポートへ配送できる

- 箇所: [oauth.rs](../../crates/node/src/oauth.rs#L124)（`redirect_parts`）、[oauth.rs](../../crates/node/src/oauth.rs#L254)（比較）、[oauth.rs](../../crates/node/src/oauth.rs#L316)（code の redirect）
- 攻撃:
  1. 攻撃者 A が、正規アプリ V の `client_id` と登録 redirect の path（例 `/callback`）を知る。
  2. `GET /oauth/authorize?client_id=<V>&redirect_uri=http://127.0.0.1:9999/callback&code_challenge=<Aが生成>&state=x&scope=read:all write:all` を送る。
  3. `redirect_parts` は `(host, remainder)` だけを返し、port を比較対象に含めない。登録 `:43123` と要求 `:9999` が一致扱いになる。
  4. 所有者が承認すると、`Authorization.redirect` は要求側の `:9999` として保存され、`decide` はそのポートへ code を返す。
  5. A は自分が作った PKCE challenge の verifier を知っているので、`/oauth/token` で交換できる。`exchange` は `code.redirect` と要求 redirect の文字列一致しか見ないため通る。
- 影響: 所有者の1回の承認で、信頼済みアプリ V の app_id と、要求した任意 grants（read/write all まで）を持つ access/refresh token を取得できる。以後 V として全 Content を読み書きできる。
- 根拠: `redirect_parts` の戻り値に port がなく、`start` は要求側 redirect をそのまま保存している。RFC 6749 §3.1.2.3 の完全一致要求に反する。
- 修正: 正規化した `scheme://host:port/path?query` の完全一致にし、`Authorization.redirect` には `client.redirect` を保存する。`decide`/`code` も登録値のみを使う。「同一 path・ポートだけ違う要求は 400」の回帰テストを追加する。
- 確度: 確認済み

### H-02 [High][harmiond/core] 認証前の接続スロット占有で、App API・OAuth・管理 UI・Peer を同時に停止できる

- 箇所:
  - App API: [app.rs](../../crates/net-native/src/app.rs#L71)（16枠）、[app.rs](../../crates/net-native/src/app.rs#L95)（permit 取得）
  - OAuth: [oauth_browser.rs](../../crates/net-native/src/oauth_browser.rs#L151)、[oauth_browser.rs](../../crates/net-native/src/oauth_browser.rs#L165)
  - 管理 UI: [server.rs](../../apps/admin/src/server.rs#L164)、[server.rs](../../apps/admin/src/server.rs#L178)
  - Peer: [peer.rs](../../crates/net-native/src/peer.rs#L80)、[peer.rs](../../crates/net-native/src/peer.rs#L95)、[peer_v2.rs](../../crates/net-native/src/peer_v2.rs#L95)、[peer_v2.rs](../../crates/net-native/src/peer_v2.rs#L110)
- 攻撃: loopback は全ローカルユーザー／全 Android アプリで共有される。攻撃者は各リスナーへ TCP 接続を張り、TLS ClientHello も HTTP ヘッダも送らずに待つ。permit はハンドシェイク前に取得され、失敗時は 503 も返さず accept を捨てるだけなので、16本（Peer v2 は8本）保持すれば新規接続は永久に拒否される。
- 影響:
  - App API: `get`/`save`/`query`/`owner-*` と、それを経由する `harmion` CLI・`harmion-admin`・全アプリが応答不能。
  - OAuth: 新規認可・接続が開始できない。
  - 管理 UI: 16枠を150秒保持で占有。
  - Peer: LAN 側から同期を停止。`peer.rs` は TLS 前に `peers()` の DB トランザクションまで実行するため、DB ワーカーも争奪される。
  - 保持時間は App 60秒、OAuth 30秒、管理 150秒、Peer 15/45秒。張り直しで恒久化できる。
- 根拠: permit が `acceptor.accept(tcp)` より前に取得され、ハンドシェイク専用の短い期限・送信元単位のバケット・枯渇時の 503 がない。
- 修正: (1) permit を TLS ハンドシェイク完了後（できれば HTTP ヘッダ読取り後）に取得、(2) ハンドシェイク＋ヘッダに 5〜10 秒の期限、(3) 枯渇時は 503 `capacity`、(4) UID/IP 単位の同時接続上限、(5) `peer.rs` の `peers()` 読み出しを認証後または起動時キャッシュへ移動。
- 確度: 確認済み（静的）。攻撃の実測は未実施。

### H-03 [High][core] Provider WebSocket の送信が無制限キューになり、応答を読まない Provider が daemon を OOM させる

- 箇所: [service.rs](../../crates/net-native/src/interpreter/service.rs#L743)（`mpsc::unbounded_channel`）、[service.rs](../../crates/net-native/src/interpreter/service.rs#L521)（一括 push）、[service.rs](../../crates/net-native/src/interpreter/service.rs#L825)（writer）
- 攻撃:
  1. `provide` を持つ承認済みアプリ（または単にハングした正規 Provider）が `/provider/v1/connect` に attach し、以後ソケットを読まない。
  2. 呼び出し側が `interpreter-call-stream` で 1 呼び出し最大 128 MiB の入力を送る。`dispatch` は全 chunk を `Vec<Json>` に構築し、無制限チャネルへ一括 push する。
  3. Provider が読まないため writer が `send_json → write_all` で停止し、キューは排水されない。呼び出しは timeout でスロットだけ解放され、メッセージは残る。
  4. Provider から `RpcMessage::Request` を送り続けるだけでも、`method not found` のエラー応答が同じキューに積まれる。
- 影響: ノードプロセスのメモリを無制限に消費し OOM/abort。App API・同期・管理 UI すべてが停止する。悪意がなくても Provider の停止だけで発生する。
- 根拠: キューにバイト/件数上限がない。同時実行上限（全体32/アプリ8）はキュー滞留量を制限しない。`ProviderCommand::Close` も同じキュー末尾に並ぶため、置換・grant 剥奪でも停止した Provider を即座に閉じられない。
- 修正: `mpsc::channel(N)` にして `send().await`/`try_send` で backpressure をかけ、Provider 単位の未送信バイト予算（例 8 MiB）超過で当該 Provider を切断する。書き込みに deadline を付け、キャンセル時は未送信メッセージを捨てる。
- 確度: 確認済み

### H-04 [High][worker] 未認証 body が直列化キューに滞留し、isolate メモリを枯渇させる

- 箇所: [worker.js](../../deploy/cloudflare/src/worker.js#L218)（body 読み込み）、[worker.js](../../deploy/cloudflare/src/worker.js#L225)（キュー投入）、[worker.js](../../deploy/cloudflare/src/worker.js#L228)（`runExclusive`）
- 攻撃: 誰でも `POST /peer/v2/exchange` に 4 MiB + 16 KiB の body を送れる。`runExclusive` は `this.tail` に Promise を積むだけで待ち行列長・同時実行数に上限がない。body はキュー投入前に読み切られ、クロージャが保持したまま順番待ちする。正しい frame である必要はない。
- 影響: N リクエスト × 約4 MiB が isolate に滞留する。Workers の isolate メモリ上限（128 MiB）に達すると OOM→500連発、正規 Peer の同期停止、cold start とリトライで課金増。数十本の並行 POST で足りる。
- 根拠: `Frame::decode` と `known_peer_identity` はキューの先頭でしか走らないため、認証失敗の判定はメモリ消費の後になる。
- 修正: `runExclusive` 前に待ち行列長の上限（例 8）を設け、超過は 503 で即返す。または `readBoundedBody` をスロット取得後に行い、`/peer/v2/exchange` の上限を実際の必要量へ下げる。
- 確度: 確認済み（コード）。実 OOM は要検証。

### H-05 [High][core] Interpreter 呼び出しが上限判定より先に全 Content 本文を実体化する

- 箇所: [invocation.rs](../../crates/node/src/interpreter/invocation.rs#L153)（`Vec::with_capacity(request.contents.len())`）、[invocation.rs](../../crates/node/src/interpreter/invocation.rs#L178)（全体の再シリアライズ）、[invocation.rs](../../crates/node/src/interpreter/invocation.rs#L196)（サイズ判定）
- 攻撃: `call` 権限を持つアプリが、1 MiB の `interpreter-call` 本文に約 6,900 個の ContentSelection を詰める。`prepare_call_in_tx` は選択ごとに `read_content_graph` → `provider_content_json` で本文を JSON に複製し、最後に `serde_json::to_vec(&contents)` でもう一往復コピーする。サイズ判定はその後。
- 影響: 小さな要求1本で数 GiB の同時確保が DB ワーカースレッド上で起き、OOM killer によるノード停止。`MAX_CALL_REQUEST_BYTES`/`MAX_PROVIDER_MESSAGE_BYTES` の意図した上限が防御として機能しない。
- 根拠: 上限チェックが実体化後。streaming 経路でも 178 の `encoded` は未使用のまま必ず確保される。同じ Content を複数 selection で指せるため増幅率は選択数に比例する。
- 修正: (1) `request.contents.len()` に上限（例 256）、(2) 本文を clone する前に snapshot の `body.len()+attributes` 合計を見積もって予算超過なら即拒否、(3) streaming では 178 の `encoded` を削除、(4) 可能なら chunk 単位で Provider へ流す。
- 確度: 確認済み

## 4. Medium

### M-01 [Medium][core] `connect-start` の 60回/分バジェットは 32 pending 枠を守れず、未認証で接続フローを恒久停止できる

- 箇所: [connect.rs](../../crates/net-native/src/connect.rs#L25)（60/分）、[connect.rs](../../crates/node/src/connect.rs#L147)（32枠）
- 攻撃: `connect-start` は未認証。32 リクエストで `MAX_PENDING_CONNECTIONS = 32` を埋められる。予算は 60/分なので 32 枠より大きい。pending は 15 分残り、15 分ごとに補充できる。
- 影響: 正当なアプリの初回接続・OAuth クライアント作成が `connection_capacity`（429）で恒久失敗。管理 UI に攻撃者の要求が並ぶ。
- 修正: 容量時に最古の未承認 pending を追い出して挿入する。`CONNECT_START_BURST` を 32 未満（例 8）に下げ、送信元別の枠を設ける。
- 確度: 確認済み

### M-02 [Medium][worker] outbound 応答のサイズ上限がバッファ完了後にしか効かない

- 箇所: [host-api.js](../../deploy/cloudflare/src/host-api.js#L52)
- 攻撃: 参加済みまたは侵害された Peer が、challenge 応答または exchange 応答として数百 MB を返す。`AbortSignal.timeout(15000)` は時間しか制限せず、15 秒あれば十分な量を流せる。
- 影響: isolate のメモリ枯渇・課金増。`alarm`/`/internal/sync` のスロットを保持したまま失敗するため、その間の全 Peer 要求が止まる。
- 修正: `content-length` の事前検査に加え、`response.body` をリーダで読み `MAX_FRAME_BYTES` 超過時に `reader.cancel()` して失敗させる。
- 確度: 確認済み

### M-03 [Medium][worker] 未認証要求が認証前に DO の書込みトランザクション（DDL＋identity INSERT）を実行する

- 箇所: [do_bridge.rs](../../crates/worker/src/do_bridge.rs#L370)（`admin_handle` が `open()` を先に呼ぶ）、[do_bridge.rs](../../crates/worker/src/do_bridge.rs#L311)（`peer_handle` も同様）、[store.rs](../../crates/worker/src/store.rs#L56)
- 攻撃: `POST /admin/x`（body 0 バイト）または `POST /peer/v2/exchange`（1 バイトのゴミ）を送る。`open()` は frame 解析・bearer 判定より前に走り、毎回 `BEGIN IMMEDIATE` 相当のトランザクションで 13 文の DDL と `INSERT OR IGNORE INTO schema_marker` を実行する。
- 影響: 認証なしで書込みトランザクションとシリアライズ枠を消費。新規 DO では未認証要求が schema と `meta.identity` を作る。大量に投げると正規 Peer の同期を締め出し、課金も増える。
- 修正: `admin_handle` の先頭で `bearer_matches` を先に評価し、失敗時は `open()` を呼ばず 401。`peer_handle` は entry 側の前置検査を通過した後に `open()`。`open` を isolate 単位でメモ化する。
- 確度: 確認済み

### M-04 [Medium][harmiond] 管理セッションの生トークンをノードへ送り、DB と `owner-status` に残す

- 箇所: [server.rs](../../apps/admin/src/server.rs#L142)（生トークンを返す）、[api.rs](../../apps/admin/src/api.rs#L64)（`session` として送信）、[owner.rs](../../crates/node/src/owner.rs#L324)（監査に保存）、[owner.rs](../../crates/node/src/owner.rs#L149)（`owner-status` が hex で返す）
- 攻撃: 管理 UI で R2 を1回実行した owner、または `owner-status` の出力を見た者・その出力が貼られた報告物・バックアップ。`session` は `owner_challenge` と `owner_audit` に生値で保存され、`owner-status` が返す。セッション有効期間（アイドル10分・絶対30分）内なら、その値を `Authorization: Bearer` に付けるだけで R0/R1 をブラウザ外から実行できる。
- 影響: ブラウザの Bearer セッショントークンそのものが平文で永続化・表示される。R2 だけが端末承認で止まる。
- 修正: `session` には `SHA-256(token)` 等の相関 ID を渡し、生トークンは admin プロセス内だけに保持する。`owner-status`/audit に bearer と同値の文字列を出さない。
- 確度: 確認済み

### M-05 [Medium][android] 未認証 `ensureRunning()` が利用者参照を取らず、アイドル停止が永久に働かない

- 箇所: [HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt#L106)、[NodeRuntimeController.kt](../../android/app/src/main/java/org/harmion/android/core/NodeRuntimeController.kt#L136)
- 攻撃: 任意の第三者アプリが `bindService` → `ensureRunning()` を1回呼ぶだけ。ノード未起動なら `ensureStarted()` が runtime を起動するが `users` は 0 のままで、`release()` が一度も呼ばれないため `idleJob`（30秒後の `stopLocked`）がスケジュールされない。以後 `running` が true なので早期 return し、スロットルも消費しない。
- 影響: 一度の呼び出しでノードが無期限に常駐する。設計の「既定では着信待ちの常駐をしない」と `IDLE_STOP_MILLIS = 30_000` のプライバシー／バッテリー特性が、無認可アプリの単発呼び出しで無効化される（loopback の App API リスナーも開きっぱなしになる）。
- 修正: `ensureRunning()` を「`acquire()` → 有限時間（例 60 秒）後に `release()` する期限付き参照」に変える。あるいは `startLocked()` で `users == 0` のときもアイドルタイマーを張る。
- 確度: 確認済み

### M-06 [Medium][android] 承認トークン表が未承認アプリに枯渇させられ、正当な承認が拒否される

- 箇所: [ApprovalRegistry.kt](../../android/app/src/main/java/org/harmion/android/approval/ApprovalRegistry.kt#L25)（`MAX_PENDING = 16`、`MAX_PENDING_PER_APP = 4`）、[HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt#L168)
- 攻撃: 悪性アプリ4個（UID 4個）が、各4回 `beginApproval` を呼ぶ（1秒/UID のスロットル内）。4+4+4+4 = 16 で満杯。以降、正当アプリの `beginApproval` は `too_many_requests` を返し、承認 UI を開けない。grant の TTL は15分なので補充可能。
- 影響: オーナーがどの新規アプリも承認できなくなる（Binder 層だけで完結し、ネットワークも不要）。
- 修正: `(uid, connectionId)` をキーに同一接続の再登録は既存 token を返す（1接続1 grant）。容量時は最古を追い出す。`CallerAccess` の記録を `registerCaller()`（`status == "completed"` 検証済み）に一本化する。
- 確度: 確認済み

### M-07 [Medium][android] SDK の既定 `NODE_CERT_SHA256` が debug 証明書で、release ビルドが黙って開発鍵を信頼する

- 箇所: [build.gradle.kts](../../android/sdk/build.gradle.kts#L17)
- 攻撃: 既定値 `4870b91c…b0992` は実測で `target/android-home/debug.keystore` の SHA-256（`48:70:B9:1C:…:09:92`）と一致する。`release-app.sh` は `-PharmionNodeCertSha256` を必須にしているが、Gradle 自体は検証しない。`gradle :app:assembleRelease` 直叩きや mote/folio をソースからビルドする第三者環境では、release APK が debug 証明書を pin したまま出荷され得る。
- 影響: ノードアプリの署名検証（F-08）が、debug 鍵で署名された偽「Harmion ノード」APK を正規ノードとして受理する。偽ノードは `connectionInfo()` を詐称して任意の endpoint/証明書を返せるため、以後の保存内容が攻撃者の TLS 終端に送られる。
- 修正: `release` ビルドで property 未指定なら `error()` で失敗させる。既定値を削除し、`local.properties` 由来の明示指定のみ許可する。
- 確度: 確認済み（既定値＝debug 証明書は実測）

### M-08 [Medium][android] `beginApproval`/`registerCaller` が接続要求を呼び出しパッケージに束縛していない

- 箇所: [HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt#L131)、[ApprovalActivity.kt](../../android/app/src/main/java/org/harmion/android/approval/ApprovalActivity.kt#L306)
- 攻撃: 両メソッドは「connection が pending/completed か」と「secret の一致」だけを検証し、その接続を誰が作ったかを照合しない。`ApprovalActivity` はオーナーの承認直後に `CallerAccess.record(pending.packageName, …)` を行う。したがって、`connection_id` と `request_secret` を入手した別アプリは、自分のパッケージ名で `beginApproval` → オーナーに承認させる → 自分のパッケージが `CallerAccess` に載る。
- 影響: 承認済み呼び出し元の権限（ノード識別子・ピア数・同期状態・OAuth origin/root）を、接続を作っていないアプリが取得できる。データ token は PKCE verifier 不在のため取得できない（機密性の破壊は限定的）。
- 前提: secret（32 バイト）の入手が必要。`verification_url` の fragment や `connect-status` 応答に現れるため、同一端末上の漏洩経路と組み合わさると成立する。
- 修正: `ApprovalActivity` での `CallerAccess.record` を削除し、`registerCaller`（`status == "completed"` = PKCE 完了が前提）だけが記録する。加えて `connect-start` 時にノード側で offer の client 情報と接続行を結び、`registerCaller` でパッケージ名との一致を要求する。
- 確度: 確認済み（コード経路）／secret 入手経路は要検証

### M-09 [Medium][core] R2（所有者承認）が HTTP ルータの操作名 allowlist だけで強制され、未知操作は fail-open

- 箇所: [owner.rs](../../crates/protocol/src/owner.rs#L68)（`_ => Risk::Read`）、[app.rs](../../crates/net-native/src/app.rs#L413)
- 攻撃: R2 の実検査は `net-native` の `respond` にしかなく、`application::change_grants` / `membership_state::approve` / `export::start` など node のユースケースは「管理者資格情報であること」しか要求しない。node を直接埋め込む別ホストや、`/app/v1/` 配下に追加された新操作で `risk()` に登録し忘れたものは、所有者署名なしで実行できる。
- 影響: 「admin.secret 窃取だけでは R2 を実行できない」という中核保証が、ホスト実装と名前表の一致に依存する。改名・追加の1箇所の漏れで grant 変更・退役・export が無承認で通る。
- 修正: `owner::authorize` が単回消費の `OwnerApproved(operation, args_hash)` トークンを返し、R2 ユースケースがそれを受け取る型にする。`risk()` の default を `Risk::Owner`（未知は拒否）に変更する。
- 確度: 確認済み

### M-10 [Medium][core] `get`/`save` が Read/Write 検査より先に Content の全履歴を読み込み・再検証する

- 箇所: [application.rs](../../crates/node/src/application.rs#L218)（`get`）、[application.rs](../../crates/node/src/application.rs#L455)（`save`）
- 攻撃: 認証済みなら grant を問わず（read を失ったアプリでも）既知の Content ID に対して `get` を送る。`read_content_graph` は当該 Content の全更新（各 ≤1 MiB）を読み込み Graph を再構築・再検証する。Content ごとの更新数上限・履歴圧縮はない。
- 影響: 更新を積んだ Content（例 500 件 × 1 MiB）に対し、1 リクエストで数百 MB の確保と全件再検証が走る。権限のないアプリでも ID を知っていれば反復でき、CPU/メモリ枯渇。`save` も同じ順序。
- 修正: 可視性判定を軽量投影（kinds/存在）で先に行う。または Content あたりの履歴上限（更新件数・バイト）を設けて拒否する。
- 確度: 確認済み

### M-11 [Medium][harmiond] 起動のたびに host admin credential を全権限へ戻す（監査記録なし）

- 箇所: [runtime.rs](../../crates/runtime/src/runtime.rs#L118)
- 攻撃: 所有者が別の admin app から host admin（`admin.secret`）の grant を縮小・期限設定して被害範囲を限定しようとする。あるいは Android 旧 UI が外した manage 権限を修復する正規経路。
- 影響: 次回起動で縮小・失効・期限が黙って巻き戻り、`owner_audit` にも記録されない。ファイル秘密に対する減衰（attenuation）が永続しないことを owner が検知できない。
- 修正: 修復を明示 opt-in にする、または「manage_apps/manage_nodes の欠落」だけを戻して `expires_at`・`revoked` は保持し、必ず audit entry を残す。
- 確度: 確認済み（設計意図とのトレードオフあり）

### M-12 [Medium][worker] `ALLOW_REPROVISION=1` 下で bootstrap token 保持者が任意の Peer pin を恒久追加できる

- 箇所: [worker.js](../../deploy/cloudflare/src/worker.js#L495)、[provisioning.rs](../../crates/node/src/provisioning.rs#L99)
- 攻撃: bootstrap token（漏洩、または deploy に残った古い値）を持つ者が、既存と同じ `own` と `root` を保ったまま `contacts` だけ攻撃者ノードに差し替えた manifest を再送する。`provisioning::provision` は `contacts` を検査なしに `identity::pin` するだけ。
- 影響: `OwnerRegistration` provenance の pin が恒久的に追加され、そのノードが challenge/exchange の認証を通り、record を push できる。pin を削除する API はない。
- 修正: 再適用時は「要求された contacts が既存 pin 集合の部分集合であること」を要求する。または `ALLOW_REPROVISION=1` でも contacts を無視して同一性だけ検証する。
- 確度: 確認済み

### M-13 [Medium][worker] `ClockReversal` の恒久 fail-closed に復旧経路がない

- 箇所: [challenge.rs](../../crates/worker/src/challenge.rs#L173)、[challenge.rs](../../crates/worker/src/challenge.rs#L314)
- 攻撃: 攻撃者が時刻を操作する経路はないが、platform 側の clock 異常（isolate 間 skew、NTP 跳躍）で一度でも未来の wall clock で challenge が commit されると、durable high-water が未来に固定される。以後 `observed < high_water` が恒久成立。
- 影響: Peer 入口が全要求 503 になり、同期が完全停止する。`reset_generation` は実装されているが、Worker のどの route/admin 操作からも呼ばれない（native は起動時に呼ぶ）。
- 修正: `admin_handle` に `reset-transport`（bearer 必須・書込み操作として明示）を追加して `reset_generation` を露出する。または起動時に一度だけ high-water を再評価する。
- 確度: 確認済み

### M-14 [Medium][harmiond] `harmion owner-recover` の回復コードが argv に載る

- 箇所: [cli.rs](../../apps/cli/src/cli.rs#L119)、[main.rs](../../apps/cli/src/main.rs#L375)
- 攻撃: 別 OS ユーザーが `ps` または `/proc/<pid>/cmdline`（既定 0444）を読む。回復コードは 32 バイトの使い捨て秘密で、全 owner credential を新しい鍵に置き換える権限を持つ。
- 影響: オフライン回復用の break-glass secret が同時刻の任意の local user に開示される。単独では admin credential を要するが、admin.secret の漏洩・バックアップ・将来の経路変更と組み合わさるとクラスタ全体の所有者交代に至る。`docs/ops/linux-service.md` の「credential を argv に載せない」という不変条件にも反する。
- 修正: `--recovery-code-file PATH`（0600 検査）または TTY からの no-echo 入力に変更し、位置引数を廃止する。
- 確度: 確認済み

### M-15 [Medium][harmiond] CLI の R2 承認プロンプトが「対象」を表示しない

- 箇所: [main.rs](../../apps/cli/src/main.rs#L261)（ほか `:191`, `:327`）
- 攻撃: owner が外部の指示（フィッシング、チャットのコマンド例）に従って `harmion --node main change-grants /tmp/x.json` や `approve /tmp/peer.json` を実行する。プロンプトは「change-grants: /tmp/x.json の内容を適用」としか出さず、grant の内容・対象 app_id・Node ID・cluster・endpoint を一切見せない。
- 影響: R2 の最後の防衛線である端末承認が実質「パスの承認」になり、全権限付与や攻撃ノードの参加承認を owner が内容を知らずに承認し得る。管理 UI 側は `api::approval_summary` で詳細を出すため、保証水準が CLI と UI で非対称。
- 修正: body をパースして型付き要約を生成する（change-grants: app_id + grants + revoked + expires_at、approve/join: node_id/cluster/endpoint、provision: peer digest、recover: 新鍵の fingerprint）。制御文字を除去し1行に潰す。
- 確度: 確認済み

## 5. Low

| ID | 領域 | 箇所 | 内容 | 修正 |
|---|---|---|---|---|
| L-01 | harmiond | [harmion-backup.sh](../../deploy/backup/harmion-backup.sh#L187) | `HARMION_BACKUP_KEEP=0` が当日分を含む全世代を削除する | `keep >= 1` を強制、今回のキーを削除候補から除外 |
| L-02 | harmiond | [harmion-backup@.service](../../deploy/systemd/harmion-backup@.service#L15) | `backup.env` に secret を直書きする手順で mode 検証がない | `install -m 600` で先に作成、`ExecStartPre` で検査 |
| L-03 | harmiond | [harmion@.service](../../deploy/systemd/harmion@.service#L6) | 隔離が `NoNewPrivileges` のみ | `ProtectSystem=strict`, `ReadWritePaths`, `PrivateTmp`, `RestrictAddressFamilies`, `MemoryMax` |
| L-04 | harmiond | [main.rs](../../apps/daemon/src/main.rs#L91) | snapshot が restore で使わない `admin.secret`・TLS/iroh 鍵まで含む | `node.json` + `node.db` に限定（鍵複製は別手順に分離） |
| L-05 | harmiond | [runtime.rs](../../crates/runtime/src/runtime.rs#L329) | background タスクの失敗が `runtime.failure()` に現れず、同期停止のまま ready を維持 | background も `catch_unwind` で failure チャネルへ |
| L-06 | worker | [worker.js](../../deploy/cloudflare/src/worker.js#L185) | `/ready` が未認証で欠落 env 名・provisioning 状態を開示 | bearer 必須、または `{ok:false}` のみ |
| L-07 | worker | [worker.js](../../deploy/cloudflare/src/worker.js#L242) | `/internal/*` の強制同期にレート制限がない | 直近実行時刻を保存し最小間隔で 429 |
| L-08 | worker | [store.rs](../../crates/worker/src/store.rs#L705) | `latest_cursor` が `ORDER BY rowid DESC` で UPSERT 後の更新を反映しない | `updated_at` 列で選ぶ |
| L-09 | worker | [worker.js](../../deploy/cloudflare/src/worker.js#L269) | Peer 入口が query string を受理し、署名対象と実 URL がずれる。応答に `no-store` なし | `url.search` を拒否、`cache-control: no-store` |
| L-10 | core | [sshsig.rs](../../crates/node/src/sshsig.rs#L150) | `reserved` 非空を受理（OpenSSH との parser differential） | `!reserved.is_empty()` を拒否 |
| L-11 | core | [json.rs](../../crates/protocol/src/json.rs#L50) | `decode_app_json` が深さ×サイズで再パース（R64 残件） | 1回走査の自前パーサ、`decode_rpc` も strict に |
| L-12 | core | [subscription.rs](../../crates/node/src/subscription.rs#L439) | `count_visible` の usize 減算が underflow し得る | `saturating_sub` |
| L-13 | core | [owner.rs](../../crates/node/src/owner.rs#L526) | recovery code の照合が定数時間でない | `ct_eq` |
| L-14 | core | [oauth.rs](../../crates/node/src/oauth.rs#L258) | `/oauth/authorize` にレート制限がなく pending 128 件を占有できる | client 単位の token bucket |
| L-15 | core | [runtime.rs](../../crates/runtime/src/runtime.rs#L141) | `verify_database_files` 後、`node.db` を生パスで再オープン（TOCTOU） | 検証済み fd を SQLite に渡す |
| L-16 | core | [lib.rs](../../crates/local/src/lib.rs#L179) | `daemon.lock` の unlink→再作成レースで二重起動 | ディレクトリ fd を flock、`(dev, ino)` 再検証 |
| L-17 | android | [ApprovalActivity.kt](../../android/app/src/main/java/org/harmion/android/approval/ApprovalActivity.kt#L119) | API 29–33 の起動元検証が referrer 依存で偽装可能 | API 29–33 は外部起動を拒否 |
| L-18 | android | [MainActivity.kt](../../android/app/src/main/java/org/harmion/android/ui/MainActivity.kt#L68) | exported Activity の `sync=true` extra でポリシーを迂回した同期 | 内部 PendingIntent/非公開 broadcast に置換 |
| L-19 | android | [CallerAccess.kt](../../android/app/src/main/java/org/harmion/android/service/CallerAccess.kt#L34) | grant の期限切れを `CallerAccess` が反映しない | `expiresAt` を保存して比較 |
| L-20 | android | [HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt#L271) | 同一 UID 共有時のアプリ識別が非決定的 | 登録済み package と一致するものを選ぶ |
| L-21 | android | [ApprovalActivity.kt](../../android/app/src/main/java/org/harmion/android/approval/ApprovalActivity.kt#L115) | 同一 token で承認画面を繰り返し表示できる | 1 token 1 回に制限 |
| L-22 | android | [Qr.kt](../../android/app/src/main/java/org/harmion/android/ui/Qr.kt#L45) | gzip 展開に上限がなく圧縮爆弾で OOM | 上限付き読み取り（例 1 MiB） |
| L-23 | 供給網 | [ci.yml](../../.github/workflows/ci.yml#L47) | CI に `cargo audit`/`cargo deny` がない。`cargo audit` では `paste` の unmaintained のみ検出 | CI に audit を追加 |
| L-24 | core/SDK | [subscription_cache.rs](../../crates/client/src/subscription_cache.rs#L500) | キャッシュの staging/ディレクトリが symlink 安全でなく、同一 UID プロセスが任意ファイルを切り詰め・偽キャッシュを植えられる | `create_new`/`O_NOFOLLOW`、ディレクトリの所有者/mode 検証 |

## 6. 既知残件の再評価（R64 / R67 / R68）

- **R64「既存 OAuth client への接続要求は name/redirect の一致だけで束縛」**: 依然として同じ。H-01 により悪化。`connect-approve` は文字列完全一致で安全側だが、OAuth code 経路はポートを無視するため「承認画面の情報量で緩和」という前提が弱っている（画面ではポートだけが違う）。
- **R64「owner statement の target/session を authorize 時に照合しない」**: 変更なし。`args_hash` が本文バイト列を束縛し、`operation` と challenge 発行 app も一致検査されるため、target/session は監査相関のみで認可根拠になっておらず、悪用は示せない。
- **R64「`decode_app_json` の入れ子走査は深さ×サイズ」**: 残存（L-11）。増悪なし。
- **R64「`VACUUM INTO` は文字列補間」**: `'` の二重化により注入不可（非 UTF-8 パスは `to_string_lossy` で別パスになり、chmod 失敗で fail-closed）。ただし L-15 の TOCTOU は残る。
- **R64「起動時 search projection 検査なし」**: 未修正。認可は再検査されるため機密性の破れにはならないが、破損検出は依然として無い。
- **R64 の `connect-start` 60回/分**: 32枠を守れておらず、主張より弱い（M-01）。
- **R67「`reset_required` の理由を区別しない」**: 残存。fail-closed（再取得要求）なので安全側。
- **R68「staging の一意化・0600」**: 確認。ただし `create_new`/`O_NOFOLLOW` とディレクトリ所有者/mode 検証が無く、symlink による任意ファイル切り詰めと偽キャッシュ設置が残る（L-24。同一 UID 限定）。
- **R41「`globalThis.__harmionDo` は isolate 共有であり得る」**: `runExclusive` で単一 DO 内は直列化されているが、旧 NODE_ID の DO alarm と新 DO が同一 isolate で動く場合の SQL 宛先は未検証。NODE_ID 変更時に古い DO を残さない運用で回避可能。要検証。

## 7. 問題なしと判断した点

- **Owner 認証**: SSHSIG の namespace 検査、埋め込み鍵 blob と登録鍵の完全一致、Ed25519/P-256 のアルゴリズム一致、境界付き `Reader`、署名 16 KiB 上限、mpint の負値・過大値拒否。statement は `HOA1\0` + 改行区切りで operation は lowercase/`-` のみ、改行注入不可。
- **Peer v2**: pin 解決→署名検証の順、challenge の commitment/class 束縛、origin 完全一致、redirect 不追従、応答の exchange/challenge hash・nonce・generation 束縛、challenge の単回 CAS 消費、`AuthClock` の単調クランプ。
- **Worker**: 署名は domain 分離された canonical frame で cluster/sender/audience/origin/route/body 全体を対象にし `verify_strict`。管理 API は読み取り専用 allowlist、`bearer_matches` は期待 token 未設定時に常に false。SQL は値バインドで、64-bit 位置は 8-byte BE BLOB で JS Number を経由しない。Rust の `Err` は rollback 用の throw へ変換され commit されない。
- **TLS**: App/Peer はハンドシェイク後に leaf を完全一致で再検査し、検証無効化の設定分岐なし。`BrowserTls` の CA は `127.0.0.1/32` の IP 制約・pathlen 0・署名鍵破棄。
- **保存**: `ProtectedDir` は `O_NOFOLLOW` + fd の fstat、uid/0700/0600/`nlink==1` 検査、一時ファイル + fsync + rename + ディレクトリ fsync、非 Unix は fail-closed。SQLite は WAL + `synchronous=FULL`、migration は単一 Immediate トランザクション。
- **OAuth**: PKCE S256 のみ、verifier 43–128/charset 検査、`ct_eq`、code の単回 CAS、refresh 再利用で family 全削除、access token と app credential の混用不可。
- **Android**: データプレーンは loopback の App API で、`PinnedEndpoint` が loopback と leaf 完全一致を強制。token は AndroidKeystore の AES-GCM、cache は `noBackupFilesDir`。`allowBackup=false` + data extraction rules。WebView は皆無。exported コンポーネントは LAUNCHER/承認/サービス/BOOT_COMPLETED のみで、`FLAG_MUTABLE` PendingIntent なし。
- **バックアップ**: token を argv に置かず `--config -`/stdin、`umask 077`、`mktemp` + trap、KV prefix を `[A-Za-z0-9_-]` に制限、credential の mode 検査、size/timeout/retry あり。

## 8. 修正優先順位

**P0（今週）**

1. H-01: redirect の完全一致（port 含む）と、code/decision に登録 redirect を使う。回帰テスト追加。
2. H-02: 全リスナーの permit をハンドシェイク後に移動、ハンドシェイク期限 5–10 秒、枯渇時 503、UID/IP 単位の上限。
3. H-03: Provider キューを bounded channel + バイト予算 + 超過時切断に。
4. H-04: Worker の待ち行列長上限（例 8）と、スロット取得後の body 読み込み。
5. H-05: selection 数上限（例 256）と、clone 前のサイズ見積り・逐次予算チェック。

**P1（次スプリント）**

6. M-01: `connect-start` の容量時に最古 pending を追い出し、burst を 32 未満に。
7. M-02/M-03: Worker outbound のストリーム上限、`open()` を bearer/path 検査後に。
8. M-04: 管理セッションは `SHA-256(token)` をノードへ渡し、生 bearer を audit に出さない。
9. M-05/M-06/M-07/M-08: Android の `ensureRunning` 参照、承認表の追い出し、release の property 強制、`registerCaller` 一本化。

**P2**

10. M-09〜M-15、Low 群。特に M-09（`risk()` の default を Owner に）と M-11（起動時 grant 復元）は、将来の変更に対する保険として早めに。

## 9. このレビューで実施していないこと

- 攻撃コードの実行、負荷試験、OOM の実測、Cloudflare 本番への試行。
- Android 実機・エミュレータでの承認フロー、Keystore、Doze、圏外復帰の確認。
- workerd / 実 Cloudflare 上での queue 長・isolate メモリの実測。
- 依存クレートの網羅的な脆弱性調査（`cargo audit` の範囲のみ）。

## 10. 追記（2026-12-02）— High の修正

H-01〜H-05 を修正した。Medium 以降は未着手。

- H-01: `redirect_target` を正規化した完全な URL（port 含む）に変更した。`Authorization.redirect` と code には登録済み redirect を保存し、exchange も正規化して比較する。`oauth::tests` と store-sqlite の IPv6 test を更新した。
- H-02: App/OAuth/admin/Peer の接続 permit を 128 に広げ、TLS ハンドシェイク 10 秒と HTTP header 10 秒の期限を追加した。リクエスト処理は別の 16 permit で制限し、枯渇時は 503 を返す。`peer.rs` は `peers()` の DB 読み取りを従来どおりハンドシェイク前に行うため、残る局所 DoS はある。
- H-03: Provider の送信を bounded channel（16 件）にし、attach/エラー応答は 5 秒、invoke の送信は呼び出しの期限内に制限した。満杯・期限超過・切断では当該 Provider を閉じる。
- H-04: Worker の直列化キューを 8 件に制限し、枠を取ってから body を読む。超過は 503。
- H-05: `MAX_CALL_CONTENTS = 256` を追加し、clone 前に raw サイズを見積もって予算超過を拒否する。exact サイズは clone 後に逐次検査する。
- 検証: `cargo fmt --all -- --check`、`cargo clippy -p harmion-node -p harmion-protocol -p harmion-net-native -p harmion-admin -p harmion-store-sqlite --all-targets -- -D warnings`、`cargo test -p harmion-node -p harmion-net-native -p harmion-admin`、`cargo test -p harmion-protocol`、`cargo test -p harmion-store-sqlite --test application --test connect`、`node --check deploy/cloudflare/src/worker.js` が成功。
- 残り: H-02 の 128 接続を保持する局所 DoS、H-04 の slow body による queue 占有、H-03 の Provider ごとのバイト予算（現在は件数上限）は、負荷試験で確認する。

## 11. 追記（2026-12-02）— Medium の修正

M-01〜M-15 を修正した。Low は未着手。

- M-01: `connect-start` が容量に達したら最古の未承認 pending を追い出し、burst を 8回/分に下げた。[connect.rs](../../crates/node/src/connect.rs)
- M-02: Worker の outbound 応答を 4 MiB + 16 KiB でストリーム打ち切りする。[host-api.js](../../deploy/cloudflare/src/host-api.js)
- M-03: Worker 管理 API は bearer 検査後に store を開き、Peer 入口は frame を decode してから開く。[do_bridge.rs](../../crates/worker/src/do_bridge.rs)
- M-04: 管理セッションは `SHA-256(token)` を相関 ID としてノードへ送り、生 bearer を audit に出さない。[server.rs](../../apps/admin/src/server.rs)
- M-05: Android の `ensureRunning` は 15 秒の期限付き参照を取得し、idle stop を復活させた。[HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt)
- M-06: 承認 token は `(uid, connectionId)` で再利用し、アプリごと1件、満杯時は最古を追い出す。[ApprovalRegistry.kt](../../android/app/src/main/java/org/harmion/android/approval/ApprovalRegistry.kt)
- M-07: SDK の release ビルドは `-PharmionNodeCertSha256` がないと失敗する。[build.gradle.kts](../../android/sdk/build.gradle.kts)
- M-08: 承認済み connection の package/cert を記録し、`registerCaller` が一致を要求する。[ApprovalActivity.kt](../../android/app/src/main/java/org/harmion/android/approval/ApprovalActivity.kt)
- M-09: `risk()` の default を `Risk::Owner` にし、既知の Read/Content 操作を明示した。`owner-challenge` は Read。[owner.rs](../../crates/protocol/src/owner.rs)
- M-10: `get`/`save` は Read/Write の安価な事前検査と 64 MiB の履歴上限を先に適用する。[application.rs](../../crates/node/src/application.rs)
- M-11: 起動時の host admin grant 復元は revoked/expiry を保持し、`manage_apps`/`manage_nodes` だけ戻す。[runtime.rs](../../crates/runtime/src/runtime.rs)
- M-12: 再 provisioning は既存 pin の部分集合だけ許可する。[provisioning.rs](../../crates/node/src/provisioning.rs)
- M-13: `/admin/reset-transport` で durable challenge generation を再生成する。[challenge.rs](../../crates/worker/src/challenge.rs)
- M-14: `owner-recover` は `--recovery-code-file`（0600）から読む。[cli.rs](../../apps/cli/src/cli.rs)
- M-15: CLI の R2 承認は change-grants/approve/join/provision の内容を要約する。[main.rs](../../apps/cli/src/main.rs)
- 検証: `cargo fmt --all -- --check`、clippy（protocol・node・runtime・store-sqlite・admin・cli・net-native、`-D warnings`）、`cargo test -p harmion-protocol -p harmion-node -p harmion-runtime -p harmion-net-native -p harmion-admin`、`cargo test -p harmion-store-sqlite --test application --test connect --test provisioning --test large_reads`、Android `:app:testDebugUnitTest`・`:sdk:testDebugUnitTest`・`:app:lintDebug`・`:sdk:lintDebug`、release dry-run（property なしで失敗、ありで成功）、`node --check`、`design_checks/oauth_process.py`・`connect_process.py`・`admin_process.py` が成功。
- 残り: M-02 の実 Cloudflare での応答サイズ、M-03 の isolate 単位キャッシュ、M-13 の実 ClockReversal からの復旧は実環境で未確認。M-05/M-08 は Android 実機での承認・再接続を未確認。

## 12. 追記（2026-12-02）— Low の一部修正

作業単位の小さい Low を修正した。大きいものは保留する。

- L-01: `HARMION_BACKUP_KEEP` は 1 以上を必須にし、アップロード直後の世代を削除対象から除外した。[harmion-backup.sh](../../deploy/backup/harmion-backup.sh)
- L-02: `backup.env` を 0600 で先に作り、追記前に mode を固定する手順にした。[linux-service.md](../ops/linux-service.md)
- L-08: Worker の cursor は更新時に delete→insert し、`latest_cursor` の rowid 順が書き込み順になるようにした。回帰テストを追加。[store.rs](../../crates/worker/src/store.rs)
- L-09: Worker の Peer 入口は query string を 400 で拒否し、応答に `cache-control: no-store` を付けた。[worker.js](../../deploy/cloudflare/src/worker.js)
- L-10: SSHSIG の `reserved` が非空なら拒否する。[sshsig.rs](../../crates/node/src/sshsig.rs)
- L-12: `count_visible` を saturating 演算にした。[subscription.rs](../../crates/node/src/subscription.rs)
- L-13: 回復コードの照合を `ct_eq` にした。[owner.rs](../../crates/node/src/owner.rs)
- L-20: 同一 UID の複数 package では、承認済み package を優先して選ぶ。[HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt)
- L-22: Peer コードの gzip 展開を 1 MiB、入力文字列を 2 MiB で制限した。[Qr.kt](../../android/app/src/main/java/org/harmion/android/ui/Qr.kt)
- 保留: L-03（systemd 隔離）、L-04（snapshot の鍵除外）、L-05（background 失敗監視）、L-06（`/ready` の情報量）、L-07（`/internal/*` の rate limit）、L-11（JSON パーサ）、L-14（OAuth 開始の rate limit）、L-15（DB TOCTOU）、L-16（lock の unlink race）、L-17（API 29–33 の referrer）、L-18（`sync` extra）、L-19（`CallerAccess` の期限）、L-21（承認画面の再表示）、L-23（CI の audit）、L-24（cache の symlink）。
- 検証: `bash -n deploy/backup/harmion-backup.sh`、`cargo fmt --all -- --check`、`cargo clippy -p harmion-node -p harmion-worker --all-targets -- -D warnings`、`cargo test -p harmion-node -p harmion-worker`、`cargo check -p harmion-worker --target wasm32-unknown-unknown`、Android `:app:testDebugUnitTest`・`:sdk:testDebugUnitTest`・`:app:lintDebug`、`node --check deploy/cloudflare/src/worker.js` が成功。
