# ノード管理の再設計

状態: 実装済み（Android SDK データプレーンのみ暫定例外）
対象: ノード管理（管理プレーン、所有者認証、アプリ認可、トランスポート、CLI/TUI、Android、遠隔ノード）
最終更新: 2026-12-31
正となる実装: [apps/cli](../../apps/cli)、[crates/node](../../crates/node)、[crates/protocol/src/management.rs](../../crates/protocol/src/management.rs)、[crates/net-native/src/management.rs](../../crates/net-native/src/management.rs)、[apps/daemon](../../apps/daemon)

実装状況: 管理プレーン/UDS/SSHブリッジ、CLI/TUI、アプリ認可の新tokenフロー、管理プロトコルの購読・進捗通知・キャンセル、TUIの検索・属性/kind編集・merge/delete/keep/restore・監査表示、Androidのin-process管理、admin.secretの廃止と旧ノード移行を実装済み。Android SDKデータプレーンだけは別UID制約のため暫定pinned loopback HTTPSを残す。

管理 Web アプリ、管理用 loopback HTTPS、アプリのブラウザ OAuth を廃止し、所有者専用の管理プレーンと Unix Domain Socket（UDS）を中心に組み直す。所有者認証の SSH assertion、監査、回復、membership、Peer の TLS、Cloudflare の別系統は維持する。

## 1. 決定の要約

| ID | 決定 |
|---|---|
| D-61 | 管理操作を App API から分離し、所有者専用の管理プレーンへ移す。アプリの grant から `ManageApps` / `ManageNodes` を外し、`admin.secret` を管理経路から外す。互換期間は設けない |
| D-62 | ローカル管理は UDS、ローカル App API は HTTP over UDS、遠隔管理は SSH stdio ブリッジで行う。ノードは管理用のネットワークリスナーを開かない。ノード実行ユーザーと SSH ログインユーザーを同じにする。Peer の TLS と Cloudflare は別系統のまま |
| D-63 | チャネル認証は OS / SSH、R2 は所有者 SSH 鍵の SSHSIG challenge 署名で行う。管理セッション用の追加認証は今は入れない。Android は Keystore で包んだ seed の SSHSIG で同じ R2 を満たす |
| D-64 | 所有者鍵の形式と検証は変えない。初回登録の認可を `admin.secret` から管理チャネルへ移し、追加・失効・回復・enforce は管理プレーンに載せる。Android は in-process の管理プレーンへ移す |
| D-65 | 管理 Web を廃止し、CLI と TUI に一本化する。承認受信箱、ノード、アプリ、所有者、export、Content の閲覧・競合・編集を TUI に載せる。Content の編集は一時ファイルと `$EDITOR` で行う。GUI は入れない |
| D-66 | ローカルノードのブラウザ OAuth を廃止する。登録・要求・所有者承認・単回 code・access/refresh・期限・失効・監査という OAuth 的な状態機械は維持し、UDS の HTTP で提供する。redirect、PKCE、loopback callback、OAuth origin、HTTPS、CA は外す |
| D-67 | 完全非対話の R2 は当面扱わない。既定を fail-closed の対話のみとし、本番用の `--non-interactive` や `--approval=stdio` は作らない。deploy-rs などの自動化は R2 以外の操作だけを扱う |
| D-68 | 互換期間なしで一斉に切り替える。移行順は管理プレーン、ローカル App API の UDS 化、アプリ認可の UDS 化、管理用 TLS/CA の削除とする |

## 2. 現状と問題

- 管理 Web アプリは loopback HTTPS、固定証明書、`admin.secret`、ブラウザセッション、起動端末での `y` 確認、R2 の SSH assertion の組み合わせで動いている。
- 遠隔ノードでは管理サーバーをそのホストで動かし、ブラウザから見るにはポート転送が要る。端末確認は遠隔ホストの TTY、所有者鍵は遠隔ホストか agent forwarding が必要になる。
- アプリ認可はブラウザ OAuth とノード専用 CA が前提で、GUI のないノードでは最初の grant 付与にブラウザがない。
- 管理画面の操作は表・承認・差分確認が中心で、ブラウザである必然性が薄い。TLS/CA/セッション/Origin/CORS/WebAuthn の複雑さだけが残る。
- Android はアプリ内の管理画面から App API と admin credential を使って管理しており、所有者鍵はすでに Ed25519 の SSH 公開鍵と SSHSIG で扱っている。管理の入口とプリンシパルがデスクトップと揃っていない。

## 3. 全体構成

```text
所有者の端末 (CLI/TUI) ── ローカル: UDS ─────────────────→ ノード管理プレーン
                        └─ 遠隔: SSH stdio ブリッジ → UDS ─┘
アプリ (native) ── HTTP over UDS ────────────────────────→ ノード App API
Android ── in-process / JNI ────────────────────────────→ ノード管理プレーン
Android SDK アプリ ── pinned loopback HTTPS（暫定）────→ ノード App API
ブラウザアプリ ── なし（必要なら将来の HTTP(S) アダプタ）─→ ノード
Peer ── iroh / 署名 HTTPS ──────────────────────────────→ ノード Peer API
Cloudflare ── 別系統 ───────────────────────────────────→ DO
```

管理プレーンと App API はノード内のユースケースを共有するが、入口とプリンシパルを分ける。管理プレーンは所有者プリンシパル、App API はアプリ資格情報と grant を使う。

## 4. 管理プレーン

- 管理操作は所有者専用の管理プレーンで実行する。管理ツールは全 grant を持つ AppPrincipal ではなく、所有者プリンシパルとして扱う。
- アプリの grant から `ManageApps` と `ManageNodes` を削除する。アプリはデータと Interpreter の grant だけを持つ。
- `admin.secret` と bootstrap admin App API 資格情報は残さない。新規ノードは admin app 行も `admin.secret` ファイルも作らず、CLI/TUI/Android の Content 操作は管理プレーン（所有者プリンシパル）、通常アプリの操作は統合接続で得た通常のアプリ資格情報を使う。旧ノードは起動時に `admin.secret` を削除し、旧 admin app 行を失効・grant 初期化する（§11）。アプリ用の資格情報発行 CLI 操作は `--app-token-file` で通常の access token を明示する。
- 管理操作の分類（R0 読み取り、R1 内容変更、R2 権限・信頼・持ち出し）と、R2 の所有者署名、監査、回復は維持する。R2 の具体例は grant 変更、参加・退役、接続・Provider 承認、Export、所有者鍵の管理。
- 管理用のネットワークリスナーは開かない。ローカルは UDS、遠隔は SSH 経由で同じ UDS に届く。
- 互換期間は設けない。移行時に App API から管理操作を外し、CLI、Android、管理 UI を管理プレーンへ一斉に切り替える。

## 5. トランスポート

### 5.1 ローカル管理: UDS

- ソケットは `$XDG_RUNTIME_DIR/harmion/` 配下に置く。ディレクトリは 0700、ソケットは 0600。ノードディレクトリには置かない。
- 接続時に OS の peer credential を検査する。Linux は `SO_PEERCRED`、macOS は `LOCAL_PEERCRED` を使い、ノードを実行している OS ユーザーと同一 UID だけを受け付ける。
- ソケットのパス長と残留ソケットを扱う。起動時に自分のソケットだけを削除・再作成する（プロセス終了時はベストエフォートで、残留は次回起動時に回収する）。
- 管理プロトコルは長さ付きフレームの JSON RPC とする。要求は `id`・`op`・base64url の `body` と任意の `challenge` / `signature`、応答は `done` / `error` かイベントフレーム（`chunk`・`progress`・`changes`）で表す。
- 1接続で通常の操作は到着順に1件ずつ実行する。待ち行列は32件までとし、実行中の通常操作と並行して `cancel`・`subscribe`・`unsubscribe` を同じ接続から受け付ける。過剰な待ち行列は `capacity` で拒否する。応答の送信側は要求 ID ごとに最終フレーム（`done`/`error`）を記録し、最終フレームより後に到着した同じ ID の通常フレーム（進捗・チャンク等）を破棄する。
- **進捗通知**: `export` と `sync` は `event="progress"` のフレームを送る。開始時に `{"operation":<op>,"phase":"started"}`、成功完了時に `{"phase":"completed"}`。`export` はさらに16チャンクごとに `{"phase":"streaming","chunks":N}` を送る。最終応答は従来どおり `done`/`error` で、クライアントは進捗を最終結果として扱わない。
- **購読**: `subscribe` の本文は `{"topics":["changes"]}`。`done` は `{"subscription":<要求id>,"topics":[...]}`。以後、ノードのローカル保存や grant 変更などの commit 通知ごとに同じ `id` で `event="changes"`、`{"topic":"changes","sequence":N}` を送る。通知は `watch` で合流させ、遅い接続のために差分を無制限に溜めない。本文や差分は含めず、受信側が必要なら読み直す。`unsubscribe` の本文は購読 id の8バイト big-endian、応答は `{"unsubscribed":bool}`。接続を閉じると購読も終わる。1接続の購読は8件まで。
- **キャンセル**: `cancel` の本文は対象要求 id の8バイト big-endian。待ち行列にある対象は除き、実行中の通常操作は中断する。対象には `error="cancelled"` を返し、`cancel` 自身には `{"cancelled":bool}` を返す。完了済み・未知の対象は `false`。対象の操作が行っていた認可は取り消さない（R2 challenge は消費済みのまま）。購読は `unsubscribe` で止める。`export` のブロッキング処理は次のチャンク書き込み前にキャンセルを確認する。
- `capabilities` は `management_subscriptions`・`management_progress`・`management_cancel` を `true` で返す。

### 5.2 ローカル App API: HTTP over UDS

- App API は既存の HTTP ルート、JSON、ステータス、エラー、WebSocket upgrade を UDS の上で提供する。HTTP の意味を再発明しない。
- SDK にトランスポート抽象を置く。ローカルは UDS、Android のサードパーティSDKアプリは別UIDでノードアプリのUDSを開けないため、当面は証明書固定の loopback HTTPS を残す（管理プレーンだけが in-process/JNI、データプレーンは Binder FD ブリッジ実装までの暫定）。将来のネットワークは TLS を使う。
- アプリ資格情報と grant の検査は従来どおり行う。UDS はトランスポートとローカルユーザーの境界であり、アプリ間の識別には使わない。
- Provider の WebSocket も UDS の HTTP upgrade に乗せる。ブラウザ Provider を作らないなら loopback HTTPS は不要になる。

### 5.3 遠隔管理: SSH stdio ブリッジ

- 所有者の端末で TUI/CLI を動かし、`ssh -T host harmiond management-bridge NODE` のブリッジ経由でリモートの UDS に接続する。バイナリのフレームを stdio で運ぶため、PTY は使わない。`management-bridge` のノード引数はリモートシェルで単一引用符にエスケープされ、ホスト名は ssh オプションと解釈されないよう検証する。
- SSH ログインユーザーはノードの実行ユーザーと同じにする。ブリッジはそのユーザーとして UDS に接続し、peer credential が一致する。
- 所有者鍵による R2 署名はクライアント側で行う。秘密鍵をノードに置かない。
- `ssh host harmion tui` で遠隔ホスト上に TUI を出すこともできるが、R2 の署名に agent forwarding が要るため副経路とする。
- 遠隔のアプリは、SSH の Unix ソケット転送（streamlocal forwarding）でノードの UDS に届ける。管理用のポート転送や追加のネットワークリスナーは要らない。

### 5.4 プラットフォーム

| 環境 | 管理 | ローカル App API |
|---|---|---|
| Linux / macOS | UDS + peer credential | HTTP over UDS |
| Windows | named pipe（ACL とクライアント確認。後回し） | named pipe（後回し） |
| Android | in-process / JNI | 暫定: pinned loopback HTTPS（SDKアプリは別UIDのためノードアプリのUDSに到達できない。BinderでFDを渡すブリッジが入るまで維持） |
| Cloudflare | 別系統の管理 API | 別系統（対象外） |

### 5.5 削除するもの

- 管理用 loopback HTTPS と証明書固定
- 管理 Web の TLS/CA、起動リンク、ブラウザセッション、Origin/CORS 検査
- 管理 UI のパスキー計画（C-5 / S-4）
- ローカルアプリ向けの OAuth origin とノード専用 CA

ノード間 Peer の TLS、署名 HTTPS、Cloudflare の HTTPS は残す。

## 6. 所有者認証と鍵登録

### 6.1 現状

- Desktop の初回登録は `harmiond owner-enroll --ssh-key PATH`。daemon 停止中にノードディレクトリロックを保持して DB を直接開き、`enroll_initial` を呼んで `enforce=1` と回復コードを一度だけ返す。`admin.secret` の管理grantは参照しない。
- Desktop の追加登録は `harmion owner enroll`。既存の所有者 assertion が必要な R2。
- Restore は credential なし・`enforce=1` にして、offline の再登録を必須にする。
- Android の初回登録はアプリ内の `enrollOwner`。実行中の node で in-process 管理チャネルから `enroll_initial` を呼ぶ（credentialが0件のときだけ成功し、`admin.secret` は確認しない）。所有者鍵はアプリが生成した Ed25519 seed で、Android Keystore の AES-GCM 鍵（生体認証必須）で包んで保存する。署名は SSHSIG、namespace は `harmion-owner`。
- Android の追加・失効・回復・enforce は既存の `OwnerAdmin` 経由で R2 を呼ぶ。

### 6.2 変更

- 鍵の形式、SSHSIG の検証、challenge、回復コード、監査は変えない。所有者 credential は全経路で SSH 公開鍵とする。
- 初回登録の認可を `admin.secret` に依存させず管理チャネルへ置く（`admin.secret` 自体は廃止）。ローカルは UDS の peer credential、遠隔は SSH ログイン、Android は所有者アプリの in-process 経路。
- 初回登録は offline / host-only のままでもよい。遠隔なら `ssh host harmiond owner-enroll` を daemon 停止中に実行する。管理プレーン経由で初回登録を許す場合は、credential が 0 のときだけに限定する。
- 追加登録、失効、回復、回復コードの再発行、enforce の切り替えは管理プレーン（TUI/CLI）に載せる。既存の所有者 assertion のまま。
- Android は in-process の管理プレーンへ移す。鍵の持ち方（Keystore で包んだ seed）と SSHSIG 署名は維持する。
- 複数の所有者 credential を持てる。端末ごとに別の鍵でよい。同じ物理 SSH 鍵を PC と Android で共有することは必須にしない。
- 現在はノード実行ユーザーと SSH ログインユーザーを同じにする。別 OS ユーザーを許す場合は、ソケットのグループ許可と所有者鍵による管理セッション署名を追加する。

## 7. 管理 UI

### 7.1 CLI と TUI

- 管理 UI は CLI と TUI に一本化する。同じクライアントライブラリと同じ管理プロトコルを使う。
- TUI はローカルで描画し、`harmion --ssh host tui` のように SSH stdio 越しに遠隔ノードへ接続する。
- 機能は承認受信箱、ノード、アプリ、所有者、export、Content の閲覧・検索・inspect・競合・編集、監査とする。Web 固有の見た目は落とす。
- 管理 Web アプリ、管理用 loopback HTTPS、ブラウザセッション、起動端末の `y` 確認は削除する。R2 は TUI/CLI が要約を表示し、所有者が確認してから署名する。
- GUI は入れない。通知が欲しければ `notify-send` などの外部フックから `harmion tui approvals` を開く。Android は既存のアプリ内 UI と通知を使う。

### 7.2 Content の編集

- 本文は 0600 の一時ファイルに書き出し、`$EDITOR` を起動する。戻ったら差分を確認して保存する。
- 保存には既存の edit token と basis を使う。競合したら保存せず、競合 UI に戻す。`$EDITOR` が失敗した、または変更がない場合も保存しない。
- 属性と kind は TUI の簡易フォームか、JSON/YAML を `$EDITOR` で編集する。現行 TUI は選択 Content の kind と属性を JSON 文書（`kinds` と `attributes`）として 0600 の一時ファイルで編集し、差分だけを `Command::Edit` で保存する。
- 管理 CLI の `harmion content attr set/unset/list` も現在の Content を取得して編集トークンを得て、対象属性だけの差分を `Command::Edit` で保存する。本文・kinds・他の属性は送らない。値は既定で文字列、`--json` で JSON 型として解釈し、`NAMESPACE.KEY` の key は `[A-Za-z][A-Za-z0-9_.-]{0,63}` に従う。要求ファイルは省略時に runtime directory の 0600 ファイルへ保存する。`content create` には初期属性用の `--attr` / `--attr-json` を追加する。
- 競合解決は候補選択とし、必要なら各候補を `$EDITOR` で開く。merge、delete、restore も既存の API を呼ぶ。現行 TUI はこれらを確認画面付きで提供する（merge は本文候補が2群のとき。3群以上は `c` の競合解決へ誘導。複数の共通祖先がある場合は最初の候補を使う）。
- Content 画面は `/` または `s` の検索（本文検索と次ページ）、`n` 次ページ、`e` 本文編集、`a` 属性/kind JSON 編集、`c` 競合解決、`m` マージ、`d` 削除、`h` 保持、`u` 復元、`i` 任意の Content ID を指定した復元を提供する。削除済み Content は通常の query/search に出ないため、再読み込み後の復元には `i` を使う。復元は削除スナップショットの全 head field（現在 Absent の属性・false の kind を含む）を送る。監査は所有者画面の行と詳細表示で確認できる。
- 一時ファイルは runtime dir に作り、終了時に削除する。本文は秘密になり得るので権限と残留に注意する。`$EDITOR` は引用符付き引数に対応し、シェルを介さずに実行する。

## 8. アプリ認可

- ローカルノードのブラウザ OAuth を廃止する。ブラウザリダイレクト、PKCE、loopback callback、OAuth origin、HTTPS、CA を外す。
- 登録、要求、所有者承認、単回 code、access/refresh、期限、失効、監査という OAuth 的な状態機械は維持する。認可の入口だけを UDS に置く。
- 流れ: アプリが UDS で接続要求を出す → ノードが要求 ID と要求 secret を返す → 所有者が TUI で承認する → アプリが要求 secret で単回 code を受け取る → UDS の HTTP の token endpoint で access/refresh に交換する → refresh は今の回転と再利用検出のまま。
- 要求 secret は要求ごとに持ち、同じ UID の別プロセスが保留要求を横取りしないようにする。grant 変更は R2 として所有者署名を要求する。
- MCP サーバーは通常の Harmion アプリとして UDS で資格情報を取得し、App API を呼ぶ。MCP クライアントと MCP サーバーの間の認証は Harmion の管理とは別。
- 将来、ブラウザアプリやリモート MCP サーバーに標準 OAuth が必要になったら、同じ状態機械の上に HTTP(S) の認可エンドポイントとリダイレクトを足す。今のうちにブラウザ層を残さない。

## 9. 遠隔ノード

- 遠隔ノードという別種のノードは作らない。同じノードの管理チャネルが UDS か SSH かの違いだけにする。
- 初期化と最初の所有者鍵登録はホスト上で行う。遠隔なら SSH ログインした状態で `harmiond init` と `harmiond owner-enroll` を実行する。管理用の秘密ファイル（旧 `admin.secret` を含む）を遠隔へコピーしない。
- ノードは所有者の OS ユーザーで動かす。SSH ログインユーザーと実行ユーザーを同じにする。
- ノード上のアプリは同じ UDS の App API を使う。grant 承認は管理 TUI/CLI で完結する。
- 所有者の端末のアプリから遠隔ノードへ接続する場合は、SSH の Unix ソケット転送で UDS を届ける。管理用のポート転送は要らない。

## 10. 非対話 R2

- 完全非対話の R2 は当面扱わない。既定は fail-closed の対話のみとする。
- 1Password の SSH agent や FIDO2 鍵は署名のたびに承認ポップアップや touch を出す。R2 は人間の存在を前提にし、鍵を持っているだけのスクリプトが勝手に完了できないようにする。
- 本番用の `--non-interactive` や `--approval=stdio` は作らない。テストはテスト用の入口で直接叩く。
- deploy-rs などの自動化は、ソフトウェアの配置、systemd unit の更新、再起動、バックアップ、読み取り、同期、ホスト専用の初期化を扱える。grant 変更、参加・退役承認、Export、所有者鍵の変更といった R2 は人間が TUI で行う。
- 将来必要になったら、明示的な opt-in、監査、可能なら FIDO2/PIV の per-use presence を条件に別途設計する。

## 11. 移行

互換期間は設けない。作業は次の順に進める。

| ID | 作業 | 内容 |
|---|---|---|
| C-12 | 管理プレーンの分離と UDS/SSH 管理チャネル | 所有者プリンシパル、管理操作の移動、UDS リスナー、SSH stdio ブリッジ、CLI の切替 |
| C-13 | CLI/TUI 管理クライアント | 承認受信箱、ノード、アプリ、所有者、export、Content の閲覧・競合・編集 |
| C-14 | ローカル App API の UDS 化 | HTTP over UDS、SDK のトランスポート抽象、ローカルアプリの切替 |
| C-15 | アプリ認可の UDS 化とブラウザ OAuth 廃止 | 要求・承認・単回 code・token 交換を UDS に移し、OAuth origin と CA を削除 |
| C-16 | Android の管理プレーン切替 | in-process 管理プレーンの呼び出し、OwnerAdmin の移行、初回登録の認可変更 |
| C-17 | 管理 Web とローカル TLS/CA の削除 | 管理 Web アプリ、管理用 loopback HTTPS、セッション、起動リンク、パスキー計画を削除 |

既存ノードを新 daemon で起動すると、旧 `node.json` の listener フィールドを落とし、`connection.json` を v2 の UDS に書き換え、旧 `admin.secret` ファイル（所有者限定の通常ファイルに限る）を削除し、旧 admin app 行（`manage_apps`/`manage_nodes` を持つ通常アプリ行）を失効・grant 初期化して OAuth/Provider を整合させる。通常アプリ、Content、所有者 credential、enforce、監査、membership は保持する。旧 `admin.secret` は資格情報としても App API から 401 で拒否される。`scripts/cleanup-legacy-admin.sh` は停止中の旧ノードの `admin.secret`・`oauth-identity.json` とホスト側の旧管理 Web 残骸も掃除できる。停止・バックアップ・旧残骸削除・再起動・アプリ再接続の運用手順は [linux-service.md §既存ノードを管理プレーンへ移行する](../ops/linux-service.md#既存ノードを管理プレーンへ移行する) を参照する。

移行の規模は、管理プレーン + UDS + SSH + CLI が 1〜2 週間程度、TUI と Content 編集が 1〜2 週間程度、アプリ認可の UDS 化が 1 週間程度、Android と削除・テスト・文書が数日〜1 週間程度の見積もり。既存機能を TUI で維持し、アプリ認可も置き換えるなら数週間〜2 か月弱。ボトルネックは TUI と Content/競合編集、アプリ認可フロー。

## 12. 未決

- Windows の named pipe とクライアント確認の実装時期。
- Android SDK データプレーンの Binder FD ブリッジを実装し、暫定 pinned loopback HTTPS を置き換える時期。
- 遠隔アプリの UDS 到達を SSH のソケット転送に固定するか、stdio ブリッジも用意するか。
- 通知フックの具体的な形式（現行 TUI は外部フックの案内のみ）。
- ノード実行ユーザーと SSH ログインユーザーを別にする場合のグループ許可と管理セッション署名。
- ブラウザアプリ・リモート MCP 向けの標準 OAuth アダプタをいつ作るか。
- PC と Android で同じ物理 SSH 鍵を使うための import / export / remote signer を用意するか。
- 回復コードを失った場合の break-glass とバックアップ復元の運用。
- TUI 検索の属性フィールド選択、3候補以上の merge 候補選択 UI、複数共通祖先の選択 UI。

## 13. 参照

- [所有者認証・承認の改善案](owner-auth.md)（SSH assertion、監査、回復。管理プレーンと UI の部分はこの文書で置き換える）
- [App API の契約](app-api.md)（現行実装の契約。管理操作とローカル OAuth はこの文書で置き換える）
- [仕様](requirements.md)（§6.2〜§6.4）
- [Architecture](architecture.md)
- [harmion-admin 管理画面 再設計案](../ops/admin.md)（廃止した旧管理 Web の歴史的記録）
- [Android ノードの設計と実装状態](../apps/node/design.md)（§9 所有者認証）
- [ロードマップ](../roadmap.md)（D-61〜D-68、C-12〜C-17）
