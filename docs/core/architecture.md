# Architectureとパッケージ構成

状態: 設計 / 対象: リポジトリ全体（Rust workspace・Android・Cloudflare）
最終更新: 2026-12-30
正となる実装: [Cargo.toml](../../Cargo.toml)、[android/](../../android)、[flake.nix](../../flake.nix)

native管理クライアントの入口はローカルではUDS、遠隔ではSSH stdioブリッジ。SDKはローカルではHTTP over UDSでApp APIを呼び、Androidはin-processで動く。`crates/local`はdaemonとSDKが共有するUnix所有者限定ファイル操作を持つ。Provider WebSocket（`/provider/v2/connect`）はJSON-RPC 2.0で複数 Provider の attach/detach・invoke・cancel・detached を実装し、UDSのHTTP upgradeで接続する。

> 2026-12-24: ノード管理とローカル App API のトランスポートは [ノード管理の再設計](node-management.md) に従い実装済み。管理プレーンは UDS / SSH、ローカル App API は HTTP over UDS、管理 UI は CLI/TUI。管理 Web (`apps/admin`)、`local-web`、ブラウザ OAuth、`admin.secret` は削除した。管理プロトコルは購読・進捗通知・キャンセルに対応する。Android の管理は in-process JNI、Android SDK アプリのデータプレーンだけは別UID制約のため pinned loopback HTTPS を暫定維持する。

[仕様](requirements.md)と[内部設計](domain.md)を実装するための構成。ユーザーからの設計委任に基づく初期選定。現在の実装範囲は [ドキュメント索引](../README.md) と [roadmap](../roadmap.md) を参照。実装の細かな型・ライブラリバージョン・wire形式は実装時に確定する。

## 1. Rustを中心にする

Contentの状態計算、保存の制御、認証認可、同期、Interpreterの仲介、端末のノードプロセスはRustで作る。別アプリやInterpreterの実装言語は制限しない。Web・Obsidian等に向けたSDKはTypeScript、Androidの起動・権限・画面等のOS統合はKotlin等の薄いホストを想定する。

Rustを選ぶ理由は、更新・操作・権限主体を型で区別し、同じ状態計算と検証をnativeとWasmで共有しやすくするため。Rustだけで認可や分散処理が正しくなるわけではなく、既存の意味モデルと共通のテストケースを用いる。

Cloudflareはworkers-rs経由でRustを利用できる。ただしnativeの実行ファイルをそのままWorkersへ配置する設計にはしない。公式のSQLストレージAPIでは同期トランザクションが提供されるため、それに適合する保存境界を設ける。具体的なRust bindingでの呼び出し方法は試作で確認する。

このプロジェクトではno_stdを目標にしない。共有部分からソケット、ファイル、Tokio、OS秘密鍵保管、Cloudflareの型を排除する。共通traitへ一律にSend + Syncを要求しない。nativeホストのスレッド境界で必要な制約を付ける。

## 実用化の優先順（2026-11-20、2026-12-30 更新）

所有者が指定した当初の順序は、復帰同期、大容量・長期運用の安定化、実際のOSと常設レプリカへの対応。OSはLinux → Android → Windowsとし、Interpreterはそれらの後に進める予定だった。ただし 2026-12-30 に Interpreter v2 を実装済みにした（[roadmap](../roadmap.md) §2、[Interpreter v2 契約](../../contracts/interpreter-v2.md)）。この優先順は OS と常設レプリカの整備を先にする判断であり、Interpreter が未着手であることを意味しない。常設レプリカはCloudflare Workers／SQLite-backed Durable Objectsを優先する。Androidはバッテリー・回線の制約がある断続接続ノードとし、常時到達可能なレプリカとは扱わない。

Linuxのユーザー常駐設定は所有者が明示的に導入する。Cloudflareの初期鍵・参加情報のbootstrap、HTTPでのノード本人確認、公開する遠隔管理操作の具体的な契約は、既存nativeのloopback所有者モデルとは分けて具体化する。この優先順だけで未定の認証・資格情報・デプロイ操作を承認済みとは扱わない。

## 2. 動作単位

一つの端末ノードは、一つのDBを所有する一つのサービスとして動く。アプリごとにCoreやDBを複製しない。OSプロセス・ブラウザ・サーバー境界を越える接続はAPIを使う。

```mermaid
flowchart TD
    App["利用アプリ / SDK"] -->|"App API"| Node["Harmionノード"]
    Admin["付属管理ツール"] -->|"管理プレーン"| Node
    Provider["Interpreter提供元"] -->|"Provider接続"| Node
    Node --> Store["ノード専用ストレージ"]
    Node <-->|"Peer API"| Peer["別の信頼済みノード"]
```

これは実行時の接続図。パッケージの依存方向とは異なる。

| 配置 | 実体 | 主な役割 |
|---|---|---|
| Linux / Windows | ユーザーごとのharmiond | ローカルAPI、DB、同期、Interpreter仲介 |
| Android | アプリ内のRustサービス＋OSホスト | 同じノード機能。起動・停止はOSホストが制御 |
| Cloudflare | Worker入口＋クラスタに対応するDurable Object | 永続レプリカ、認証済みPeer API、必要な管理経路 |
| Wiki等 | 別アプリ | Contentの意味、編集・表示、Queryの選択 |
| Interpreter提供元 | 別プロセスまたは別アプリ | 登録元アプリの権限で得たデータと明示入力による計算・表示 |
| 管理ツール | harmion CLI・TUI | 認可、参加、退役、export、競合解決 |

CloudflareのDOは初期構成で1クラスタにつき1つとし、その中のHarmion Node IDを永続化する。DOの再起動で新ノードにしない。DOのルーティングIDやURL自体は認証情報ではない。Cloudflareだけをprimaryにしない。

## 3. ノード内部の責任

| モジュール | 責任 | 持たせない責任 |
|---|---|---|
| domain | 更新検証、項目・存在グラフ、通常値選択 | DB、通信、アプリ認可 |
| application | 認可済みQuery・保存・Subscribe | Wiki構文やledgerの意味 |
| access | アプリ・管理者・peer・提供元の識別、権限判定、失効 | 独自ユーザーアカウント基盤 |
| membership | 参加・退役の管理状態と検証 | アプリのRead/Write grant |
| interpreter | 登録・発見・提供元選択・パターン認可・呼び出し仲介 | 計算の実装、呼び出し元の権限を代行するContent取得 |
| replication | ログ交換、カーソル、ページ受理、同期状態 | HTTPやirohの具体実装 |
| storage port | 意味を保つトランザクションと読出しの契約 | 汎用ORMや任意SQL実行API |
| host | サービス起動、秘密鍵保管、時計、乱数、通信、再試行の駆動 | 状態計算や認可ルールの再実装 |

access等は当初一つのnode crate内のモジュールとする。責任が違うだけで、すべて別crate・別サービスにはしない。

## 4. Cargo workspaceの分割

workspaceの主要なビルド・依存境界を示す。

| 配置 / package | 内容 | 直接依存するHarmion package |
|---|---|---|
| crates/domain / harmion-domain | ID、Content、更新、項目・存在グラフ、純粋な検証 | なし |
| crates/protocol / harmion-protocol | App/Provider/Peer APIとローカル接続認可・トークンのDTO、codec、形式バージョン | domain |
| crates/node / harmion-node | application、access、membership、interpreter、replication、storage port | domain、protocol |
| crates/store-sqlite / harmion-store-sqlite | nativeのDB接続・transaction・migration・FTS5検索索引 | domain、node |
| crates/net-native / harmion-net-native | nativeのUDS管理プレーン、HTTP over UDSのApp API、iroh、署名HTTPS Peer v2、InterpreterのProviderセッション | node、protocol、domain |
| crates/local / harmion-local | daemon・SDKが共有するUnix所有者限定のファイル操作、ロック、snapshot補助 | なし |
| （削除）crates/local-web | ブラウザOAuth・管理UI用のloopback TLS証明書発行は廃止（Android SDKデータプレーンのpinned loopback HTTPSはnet-nativeが保持） | — |
| crates/client / harmion-client | Rustのアプリ用SDK・Provider SDK・管理クライアント | protocol |
| crates/runtime / harmion-runtime | ノードの初期化・起動・停止、同期スケジューラ、同期ポリシーゲート（daemonとAndroidで共有） | node、store-sqlite、net-native |
| crates/android / harmion-android | Androidノード用のJNI cdylib。JSON APIとJNIの薄い層 | runtime |
| crates/mote-core / mote-core | Moteのcapture投影、属性、並び順、フィルタ、保存field | protocol |
| crates/wiki-core / harmion-wiki-core | 文書のブロック解析、リンク、フェンス、正規形 | なし |
| crates/client-ffi / harmion-sdk-native | Android SDK の JNI データプレーン（App API・購読・キャッシュ）。文書解析は持たない | client、protocol |
| crates/folio-ffi / harmion-folio-ffi | Folio の文書セマンティクスを UniFFI で公開（`libfolio_core`）。Folio だけが使う | wiki-core |
| apps/daemon / harmiond | nativeノードの構成・起動・設定 | node、store-sqlite、net-native |
| （削除）apps/admin | 管理 Web は CLI/TUI に置き換え、`apps/admin` は削除 | — |
| apps/cli / harmion | 管理・診断・export等のCLI | client |
| apps/mote / mote | Mote CaptureのLinux CLI | client、mote-core |
| apps/mote-hud / mote-hud | MoteデスクトップHUD（AntiWebUI/Wayland、常駐デーモンとIPC） | client、mote-core、protocol |
| apps/notes-import / harmion-notes-import | Scrapbox・Obsidianの一回限りの取込CLI | client、wiki-core |
| apps/wiki-server / harmion-wiki-server | UnixソケットJSON-RPC、ノード接続、スニペット・export、providerループ | client、wiki-core、protocol |
| apps/wiki-gui / harmion-wiki-gui | FolioのDesktop GUI | wiki-core |
| apps/wiki-lsp / harmion-wiki-lsp | Folioのstdio LSPサーバー | wiki-core |
| crates/worker / harmion-worker | 署名HTTPS Peer v2のDO host境界、SQL上のchallenge store、HTTP非依存のPeer入口、peer-onlyのnode Store（record/cursor/membership/pin）、host専用provisioning、読み取り専用のWorker管理API、wasm-bindgenのDO bridge。App/Query/OAuth面はfail closed。`hub.satler.dev` へデプロイ済みでCloudflare Accessを追加保護に使う。DO起動時の全履歴検証・管理APIのrate limit・DOのタイムトラベル復元は未実装 | domain、node、protocol |

nodeからstore-sqliteやnet-nativeへ依存しない。node側が必要なportを定義し、外側が実装して渡す。clientからnode・DB・irohへ依存しない。CLI/TUI は DB を直接開かず、管理プレーンの所有者クライアントとして操作する。通常アプリは統合接続で得たアプリ資格情報で App API を使う。ノード未起動時の初回作成は harmiond の初期化経路に限定する。

protocolはwire契約の所有者。domainの内部構造をそのまま公開APIにせずDTOと変換を設ける。共有するID等はdomainから利用できるが、クライアントへ内部グラフや秘密情報を無条件にserializeしない。

| Cargo以外の配置 | 内容 |
|---|---|
| android/ | Gradle multi-project（ノードアプリ、SDK、Mote、Folio、testclient）とJNIビルド |
| contracts/ | API契約、形式バージョン、言語間のfixture |
| deploy/ | Cloudflare Workerの配置資産、systemd unit、バックアップスクリプト |
| design_checks/ | Pythonの意味モデル検査、workerd probe、実プロセス検証 |
| docs/ | ドキュメント索引と各文書 |
| licenses/ | サードパーティ通知の生成物と定義 |

共通DTOを複数言語から使う場合は contracts の fixture で wire 互換性を確認する。Rustのenum表現の変更をそのまま公開APIの破壊的変更にしない。管理 UI は `apps/cli` の CLI/TUI（Android はアプリ内の in-process 管理 UI）が管理プレーンを操作し、管理 Web は置かない。

## 5. node crate内の構造

| module | 主な入り口・構造 |
|---|---|
| application | Query ASTの検査・評価、read、save、subscribe、export、管理操作 |
| access | OAuth、credential、principal、grant、policy、redaction |
| membership | enrollment、retirement、peer_session |
| interpreter | registry、provider_session、invocation |
| replication | handshake、page、cursor、session、sync_status |
| storage | Store / Transaction / ReadSnapshotのport、migrationの契約 |
| service | 上記を束ねるNodeService、ホストへ渡す通知・処理要求 |

NodeService は App API、管理プレーン、Peer、Provider の操作を区別する。管理操作は所有者専用の管理プレーン（UDS peer credential / SSH / Android in-process）から所有者プリンシパルとして呼び、App API はアプリ資格情報と grant だけを検査する。管理権限をアプリ grant に持たせない。ネットワークやフレームから渡された app_id や admin フラグを権限根拠にしない。認証に成功した内部コンテキストを入口が作り、各ユースケースも必要な権限を検査する。HTTP ルーターだけの認可に依存しない。

認証済みコンテキストは外部から任意に構築できない型とし、汎用のbypass_auth boolを設けない。埋込みホストは信頼境界内だが、通常アプリにnode crateの直接実行経路を公開しない。

## 6. App APIへの統一と通信

| API | 呼び出し元 | 初期通信 | 認証・権限 |
|---|---|---|---|
| App API | Wiki等のアプリ | HTTP over UDS（ローカル） | アプリ資格情報、Read/Write/Call |
| ローカル認可 | nativeアプリの認可、トークン交換、統合接続 | UDSのHTTP | 登録、所有者の承認、単回code、access/refresh、統合接続要求 |
| Provider API | Interpreter提供元 | 提供元発のUDS WS（`/provider/v2/connect`） | アプリ資格情報、`provide_patterns`、承認済み登録と `manifest_digest` |
| Peer API | 別ノード | native間iroh、HTTPS（署名HTTPS v2を含む） | ノード本人確認＋クラスタ参加資格 |

JSON-RPC 2.0をApp/Provider APIの初期候補とする。ローカル認可は登録・要求・所有者承認・単回code・access/refreshというOAuthの状態遷移を保ち、ブラウザリダイレクトとPKCEを使わないUDSのHTTPで提供する。Peer APIは同期のページ・ACK等の専用メッセージ契約とし、RPC方式の統一は強制しない。論理プロトコルと通信のframingを分ける。

net-nativeは受信bytesのサイズ制限・decode・通信認証・NodeService呼出し・応答変換を担当する。リトライやタイマーの実行はhostが行い、同期状態遷移の判断はnodeに置く。

App API はローカルでは HTTP over UDS、Android SDK アプリのデータプレーンだけは暫定 pinned loopback HTTPS で提供する。loopback に bind しても認証は省略せず、アプリ資格情報と grant を検査する。ブラウザ呼び出し用の Host/Origin/CORS、管理用 loopback HTTPS/CA、ブラウザ WS 接続 ticket は管理 Web・ブラウザ OAuth の廃止とともに削除した。管理操作は共通 App API ではなく所有者専用の管理プレーンで提供する。

Cloudflareでは初期公開面をPeer APIと管理に必要なApp APIメソッドに絞る。一般データ利用のApp APIやInterpreter提供元の常時接続は初期配置に含めず、機能発見ではUnsupportedを返す。これはCoreの機能差ではなくホストの配置方針。端末のアプリはローカルノードへ接続する。

## 7. 認証認可と管理

### 主体を分ける

- OS所有者: ローカル実行環境の信頼根拠。独自ログインサービスは作らない。
- AppPrincipal: ノードローカルのapp_idとgrant。秘密の資格情報から認証する。
- Provider: AppPrincipalの接続に `provide_patterns` と承認済み登録を結び付ける。データ参照は登録元アプリ自身の `Read<Filter>` と申告 `reads` の検査に従い、呼び出し元の Read 権限は移さない。
- PeerPrincipal: 本人確認済みNode IDと参加資格。アプリ権限とは独立。
- 管理ツール: 所有者専用の管理プレーンを使う。管理ツールを全grantを持つAppPrincipalにはしない。

Read<all>やWrite<all>だけではノード追加・grant発行はできない。管理操作はアプリのgrantに含めず、所有者専用の管理プレーンで行う。管理ツールへの誘導やInterpreter呼出しによって呼び出し元に管理権限を移さない。

### アプリの登録・失効

アプリは要求する権限を提示し、所有者の承認後にノードローカルの資格情報を受け取る。各ノードがローカルの認可サーバーとリソースサーバーになり、登録・要求・承認・単回code・access/refreshの状態機械をUDSのHTTPで提供する。初回接続はアプリ開始→管理TUI/CLIの承認→アプリのポーリング完了に統合し、Provider登録も同じ承認で行う。

初期の所有者鍵は daemon 停止中の host 専用 `harmiond owner-enroll`（または Android の in-process 初回登録）で登録し、`enforce=1` にする。管理プレーンは OS の UDS peer credential（遠隔は同じユーザーの SSH ログイン）で接続し、R2 はノードが発行した challenge への所有者 SSH 署名で認可する。管理 UI は CLI/TUI と Android アプリ内画面で、管理 Web・ブラウザセッション・専用 CA は持たない。ローカルアプリの接続は App API の `connect-start` → 所有者承認 → `connect-complete` → `oauth-token` の状態遷移を UDS の HTTP で行い、登録・要求・承認・単回 code・access/refresh・回転・再利用検出・期限・失効は node と保存層が担当する。詳細は[App API](app-api.md)と[node-management.md](node-management.md)を参照する。

長期の資格情報は推測困難な秘密として発行し、サーバー側は検証用の値を保存する。資格情報の発行・保存・交換を専門のモジュールへ閉じ込める。具体的な秘密長・検証方式・OS保管APIは実装時に選ぶ。

失効・grant変更はローカルで永続化し、以後の要求に適用する。既存の購読・Provider接続・未開始の呼出しも再評価または切断する。既に提供元へ送った入力は取り消せない。ストリーム開始時の一回の認可だけで永続的にアクセスを許可しない。

資格情報、grant、編集トークン、Provider承認、呼出し状態は同期しない。別ノードで同じアプリを使う際も、そのノードで許可する。参加・退役情報だけは管理経路で伝播する。

### Peerと遠隔管理

irohの接続上の鍵とHarmion Node IDの対応、HTTPS接続上のノード鍵の証明をmembershipへ渡して参加資格を検査する。通信の暗号化だけでクラスタ参加を認めない。署名HTTPS v2は、通常のWebPKIに加えてNode鍵の署名で本人確認し、challenge→exchangeの順に検証してからnodeの既存transactionへ渡す。既知署名identityは参加grantとは別の永続pinとして保持し、退役後もevidence交換の本人確認に使えるが、dataには現在の有効な参加状態を必要とする。wire・bounded値・未確定点は[署名HTTPSのdraft](../../contracts/https-peer-v2-draft.md)と[実装レビュー](../records/implementation-review.md) R33〜R36を参照する。

Cloudflare管理では、最初のノード鍵・参加情報の導入をデプロイ所有者のbootstrap経路で行う。その後の管理要求には所有者が明示的に与えた遠隔管理資格を必要とし、Peerとして同期できるだけでApp APIの管理メソッドを呼べるようにはしない。ユーザー操作による参加承認とその証明の伝播は既存仕様どおり。

## 8. Interpreterとクライアントの分担

InterpreterをRustの動的ライブラリとしてノード内にロードする構成は採らない。標準は別プロセス・別アプリからのProvider接続。純粋性と書き込み禁止は提供元の契約であり、プロセス分離はサンドボックスの保証ではない。

1. 提供元の名前と manifest を所有者が管理プレーンの `interpreter-approve`（TUI/CLI、R2）で承認し、アプリ grant の `provide_patterns` と `reads ⊆ Read<Filter>` をノードが検査する。初回接続では version 3 offer の一部として同じ承認にまとめる。
2. 提供元が `/provider/v2/connect` で接続し、`interpreter.attach` に `provider_id` と `manifest_digest` を添えて承認済み登録をオンラインにする。切断しても承認は残り、1本の WS で複数 Provider を多重化できる。
3. 呼び出し元は `interpreter-list` / `interpreter-describe` で manifest（入力・出力スキーマ、`reads`、`max_concurrency` 等）と `manifest_digest` を取得する。manifest は LSP の補完・Hover・Signature Help、MCP のツール定義、Folio の表示にも使う。
4. 呼び出し元は自身の `call_patterns` に従い、`provider` とピン留めした `provider_id` + `manifest_digest`、`input`、`timeout_ms`、`no_cache` を `interpreter-call` へ送る。ノードは Content や編集トークンを要求せず、Query/Subscribe も暗黙に実行しない。
5. Provider は登録元アプリの資格情報と manifest の `reads` の範囲で Content を読むか自前の索引・明示入力を使い、`data` と任意の `displays[]`（テキストまたは base64 ラスター画像）を返す。
6. ノードは `call_id` で応答を対応付け、サイズ・同時実行・deadline・キャンセル・切断を管理して同じ呼び出し元へ返す。呼び出しは冪等ではなく、切断・置換後に自動再実行しない。

v2の具体化:

- `provide_patterns` と `call_patterns` は対称な名前パターン認可で、個別名・名前空間全称（`wiki/*`）・全体全称（`*`）を持つ。Read/Write を含意しない。承認済みの名前はノード内で一意で、他アプリ占有名の置換は `replace` と `expected_manifest_digest` の R2 承認を要する。所有者の revoke は名前単位の tombstone を立て、再登録を `pending` にする。
- registryはnodeのstorage portとSQLiteに永続化する。接続・invocation・deadline・キャンセルなどの実行時状態はhost（net-native）が所有し、nodeは同期transaction内で登録検証・認可・上限判定・状態遷移を行う。
- 提供元セッションはアプリ資格情報付き WebSocket（ローカルは HTTP over UDS、Android SDK は暫定 pinned loopback HTTPS）。JSON-RPC 2.0の `interpreter.attach`・`detach`・`invoke`・`cancel`・`detached` と、256 KiB を超える応答の `interpreter.result.start` / `chunk` を使う。同じ `(provider_id, manifest_digest)` の同時 attach は一つで、新セッションは旧世代を drain し、revoke・grant 縮小時は即時 detach する。
- 呼び出しの `input` は 256 KiB・深さ128・要素32,768以下、App 本文は 320 KiB 以下、応答全体は 32 MiB 以下。`displays[]` は最大16件で、許可 media type は `text/plain`・`text/markdown` と `image/png`・`image/jpeg`・`image/webp` だけ。出力は一括応答として返し、部分結果は `partial` で表す。入力ストリーミングと `interpreter-call-stream` は持たない。
- 同時実行はノード全体32件、アプリごと8件、Provider ごと `min(max_concurrency, 32)`（既定8件）。WS フレームは 1 MiB、応答組立バッファ合計は 64 MiB。ノードは20秒ごとに Ping を送り、10秒以内の Pong がなければセッションを閉じる。
- Rust SDKはApp用のInterpreter操作（list/describe/register/unregister/watch/call/cancel）、接続要求、Provider用の`ProviderClient`を持つ。管理TUI/CLIは一覧・定義表示・承認・失効と「接続」画面を提供し、呼び出し画面は設けない。

呼び出し元は `provider_id` と `manifest_digest` を必ずピン留めし、409 `interpreter_mismatch` を受けたら `describe` を再取得する。ノードは入力・出力サイズ、同時呼出し数、deadline、キャンセル、提供元切断を扱う。呼び出しIDを提供元セッションと呼び出し元へ結び付け、別接続からの応答を受け付けない。提供元再接続で保留中の呼出しを無条件に再実行しない。切断・置換時はエラーを返し、呼び出し元が再試行を選ぶ。

SDKは認証ヘッダー、型、再接続、編集トークンの保持、request_id、Query/Subscribeの再取得を扱う。再接続で編集元を最新に差し替えず、古い編集内容の保存判断をアプリに残す。SDKは通常編集だけで全競合を解決したり、データの意味を判断したりしない。

Queryの型付きASTとSubscribeの通知DTOはprotocolが所有し、条件の検査・評価、Readとの組合せ、購読状態はnode/applicationへ置く。DB adapterは索引・検索の実行を担う。SDKはAST builderと結果キャッシュを提供できるが、認可の最終判断はサーバーで行う。

Subscribeは最新状態への追従を契約とし、upsert/remove/reset_requiredを基本にする。途中の更新はまとめられる。固定スナップショットの初期取得をsubscribeに含め、以後の変更へ欠落なく接続する。上位N件維持は初期版に含めず、保持上限超過時は再取得させる。再開カーソルや順序番号の符号化は実装時に定める。ノード間同期の受理ログを、そのまま一般アプリ向けの購読ログとして公開しない。

Wikiのリンク構文・ledgerの計算・MCPのツール定義は利用アプリ側へ置く。MCPを作るなら通常のApp APIクライアントとしてgrantを受ける。MCP経由という理由で管理権限を与えない。

## 9. ストレージと実行環境の境界

状態計算はdomain、認可とトランザクション内の処理順はnode、DBのbegin/commit/rollbackと具体クエリはadapterが所有する。

Storeの中心は「同期的なtransaction callback内で、必要な読出し・検証・書込みを行う」契約とする。transaction中にネットワーク・Interpreter・外部認証のawaitをしない。nativeではDB用スレッドへ委譲でき、DOではホストのSQLトランザクションに適合させる。nodeのユースケースをadapter側に複製しない。

SQL文字列を全環境で共通化することより、同じtransaction契約・同じ結果を優先する。nativeのSQLite driverをDOへ持ち込まない。DO adapterはworker package内で始め、native以外の利用先が増えたら別crateへ抽出する。

DBのschema version、更新形式、Peer API、App/Provider APIを別々に管理する。migrationはデータ形式に対応するホストadapterが実行し、壊れたDBを通常値だけで修復しない。

### 端末

harmiondがruntime、DB、UDSのHTTP/WS、管理プレーン、bootstrap、iroh、タイマーを構成する。Tokio等の具体runtimeはnative側で選ぶ。共有nodeが自ら常駐taskを無制限にspawnしない。

AndroidはPCのdaemonをそのまま常駐させる前提にしない。OSホストがRustサービスのライフサイクル、ネットワーク復帰、実行可能な同期時間を通知する。一般アプリは従来のApp APIを使い、OS内の起動通知や管理操作の接続はプラットフォームadapterで扱う。常時バックグラウンド同期は保証しない。

### Cloudflare

Workerは認証・サイズ制限とDOへの振分けを行い、DOホストがそのノードの永続状態を所有する。必要な参加検査・grant検査はDO側のサービス境界でも満たす。入口を通ったというだけの未検証フラグを信頼しない。

初期はHTTP要求で起動して処理を終える。同期は端末からのpush/pullで進み、常駐タイマーやiroh endpointを必要としない。後からWSS通知を追加する場合も、永続状態から再開できるようにし、メモリ内セッションを同期の正本にしない。

workers-rsで必要なSQL transaction境界を表せない場合は、薄いJS/TS bindingをhostに追加する。共有の更新・認可・同期ロジックをTypeScriptへ書き直すことは避ける。

## 10. 実装時に守る依存・検証

- domain/protocol/nodeをnativeとWasmの両方でビルドする。domain/nodeへruntime依存が混入していないかCIで確認する。
- domainのRust実装へPythonモデルのfixtureを移し、通常表示・競合・削除・復元を比較する。
- SQLiteとDOの同じ保存ケースで、認可検査・更新・ログ・カーソルの原子性を検証する。
- App/Provider/Peerの資格情報を取り違えた要求、および管理権限のないAppからの管理操作を拒否できることをテストする。
- grant失効後の購読・Provider接続、非公開kind競合、ReadなしのWrite、編集トークンの再利用を検証する。
- HTTP・irohで同じPeerプロトコルfixtureを使う。実際の切断・ACK喪失はadapterの統合テストで扱う。

最初の実装はdomain/protocol/node＋SQLite＋CLIで一台を動かし、HTTPで二台の同期とDOの保存境界を早めに試す。iroh・TS SDK・Interpreter提供元を順に接続する。Androidを後で全面的に作り直さないため、ライフサイクル境界は最初から分離する。

今回固定するのは責任と依存の方向。Rustの細かなtrait、HTTP framework、DB driver、型生成器は、それぞれの実装時に決める。現段階では空crate群やCargo.tomlを先に量産しない。

## 11. 確認した一次資料

2026-11-18に参照。製品側の機能は変わり得るため、実装時に再確認する。

- [Cloudflare WorkersのRust対応](https://developers.cloudflare.com/workers/languages/rust/): workers-rsによるRustとWorkers APIの連携。
- [SQLite-backed Durable Object Storage](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/): SQL APIと同期transaction callback。
- [worker::durable::Storage](https://docs.rs/worker/latest/worker/durable/struct.Storage.html): Rust側のstorage API。具体bindingとtransaction保証の適合は試作対象。
- [Android foreground services](https://developer.android.com/develop/background-work/services/fgs): OSが定めるサービスの動作条件。Harmion独自の常駐保証は置かない。
- [OAuth 2.0](https://www.rfc-editor.org/rfc/rfc6749)、[PKCE](https://www.rfc-editor.org/rfc/rfc7636)、[OAuth Security BCP](https://www.rfc-editor.org/rfc/rfc9700.html): 採用する認可フローの参照先。ローカル配置への適合は未検証。

## 12. ライブラリとStorage Backendの選定

- nativeのローカル認可は登録・要求・所有者承認・単回code・access/refreshとrefreshの回転・再利用検出を既存のDBトランザクションで実装する。ブラウザリダイレクト、PKCE、loopback callbackは使わない。SDKには取得済みaccess tokenでのApp API接続を追加する。
- 端末の保存はSQLite＋rusqliteを選ぶ。bundledでSQLiteを同梱する案とし、nativeではDB専用スレッドで短い同期トランザクションを実行する。
- CloudflareはSQLite-backed Durable ObjectsのSQL APIを使う。rusqliteで別DBを作らず、DO固有のtransaction adapterを実装する。
- 初期は正本、再構築可能な現在値・索引、OAuth等のローカル状態をノードDB内の別テーブルへ格納する。同期するレコードを明示し、DBファイル全体を同期しない。ノード秘密鍵は別途OS・実行環境に適した保管方法を選ぶ。
- 一時的な固定結果・カーソルのうち、Search はノードプロセスのメモリだけに置く（購読状態と同じ）。検索語と検索結果を durable な DB に書く理由はないため、再起動でカーソルを失効させる。Query は固定結果の版参照と編集トークンの basis を Content 更新と同じトランザクションで確定し、再起動をまたいで返す必要があるため SQLite に置く。保存するのは Content ID・版ID・カーソルと、アプリID・期限・版参照数・カーソル位置などの管理情報だけで、条件 AST は保存しない。Query の一時セッション表はバックアップに含めず、Search にはセッション表自体がない。既存の Query の DB セッションは代償（読み取り時の書き込み）を伴うので、Search の前例にはしない。
- 共通の保存契約は、型付きQuery条件、Read Filter、固定スナップショット、順序・ページングの意味を定める。native SQLiteでのパラメータ付きSQLと索引、Durable Objectsでの検索方法とトランザクションは、それぞれの保存アダプタが実装する。通常表示の検索用データは更新の受理と同じトランザクションで反映する。
- 検索APIでは、保存側で候補の絞り込みとページ取得を行う。単一Contentを評価するRustの実装を参照に、各アダプタで同じ比較ケースを検証する。不在とnull、正確な10進数、配列、Read Filter、時刻境界を含める。

参照: [oxide-auth](https://docs.rs/oxide-auth/latest/oxide_auth/)、[PKCE](https://docs.rs/oxide-auth/latest/oxide_auth/frontends/simple/extensions/struct.Pkce.html)、[oauth2](https://docs.rs/oauth2/latest/oauth2/)、[oauth-as](https://docs.rs/oauth-as/latest/oauth_as/)、[rusqlite](https://github.com/rusqlite/rusqlite)。採用バージョン・依存関係・実環境の挙動は実装時に確認する。
