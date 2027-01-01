# native 複数ノード同期の実行

状態: 手順 / 対象: native（harmiond・harmion CLI/TUI）
最終更新: 2026-12-31
正となる実装: [apps/daemon](../../apps/daemon)、[apps/cli](../../apps/cli)

Unix用のnative管理CLIで、署名付き参加・退役・却下証明をノード間で伝播する。Query/Subscribeはアプリ向け App API が提供し、管理プレーンの購読・進捗通知・キャンセルは CLI/TUI と管理プロトコルが扱う。ブラウザ OAuth・管理 Web・`admin.secret` は廃止した。Interpreterはnativeで登録・承認・Provider WebSocket・呼び出し仲介を実装する。Worker/DOはローカルworkerdで実装・検証し、2026-11-26にhub.satler.devへ初回デプロイ済み。CLI/TUI は OS 認証（UDS peer credential / 遠隔は SSH stdio ブリッジ）で管理プレーンへ接続し、通常アプリの App API はローカルでは HTTP over UDS を使う。

## 起動と参加

```sh
cargo build --workspace
target/debug/harmiond init ./node-a
```

出力の`cluster_id`を使って同じクラスタのBを初期化する。初期化先は存在しないdirectoryを指定する。途中で初期化が失敗したdirectoryは自動的に再初期化しない。

```sh
target/debug/harmiond init ./node-b --cluster CLUSTER_ID
```

それぞれ別terminalで起動する。

```sh
target/debug/harmiond run ./node-a
target/debug/harmiond run ./node-b
```

新規ノードのPeer通信はiroh。`iroh.secret`を0600で保持し、再起動後も同じEndpoint IDを使用する。鍵ファイルが失われた場合は起動を拒否し、自動再生成しない。相手のIPを登録する必要はない。標準はn0の公開リレー・DNS/Pkarr探索を使う開発用構成。公開リレーの本番利用は推奨されない。

自前リレーは`--relay-url https://relay.example.com`で選べる。設定はnode.jsonへ保存され、`relay_urls`に複数URLを指定することもできる。リレーだけを自前にしても標準ではDNS/Pkarr探索はn0を使う。`--discovery none`と明示的な`--relay-url`を併用すると公開探索を使わず、peer.json内のリレー経由でEndpoint IDへ接続する。この構成でリレーURL自体を変えた場合はpeer.jsonを更新して再承認する。iroh endpointのbind完了と、リレー接続・公開探索への反映完了は別であり、起動直後のsyncは未接続で失敗する場合がある。周期同期は再試行する。

ローカル App API は runtime dir 配下の UDS（`connection.json` v2 の `socket`）で提供し、管理者が選ぶ listen ポートは持たない。HTTPS Peer の検証経路は `--peer-transport https --peer-listen IP:PORT` で選ぶ。この経路だけは IP 変更時に相手へ再登録が必要。既存 node.json で use_iroh がない場合は HTTPS を維持する。承認済み Node ID の鍵を別方式の鍵へ差し替える操作は未実装で、切替後の再承認は拒否される。Android SDK アプリのデータプレーンだけは別 UID 制約のため暫定 pinned loopback HTTPS を維持する。

signed-HTTPSのPeerが所有者提供のprivate CA配下にいる場合は、そのCA証明書（DER）を`--signed-https-root /path/to/ca.der`で追加できる（繰り返し指定可）。WebPKIのchain・hostname・期限・server-auth検証は無効化されず、追加rootはtrust anchorとしてだけ使われる。通常のCloudflare公開証明書では不要。

```sh
target/debug/harmion --node ./node-a peer approve ./node-b/peer.json
target/debug/harmion --node ./node-b peer join ./node-a/peer.json
target/debug/harmion --node ./node-a sync NODE_B_ID
```

`peer.json`は公開の本人確認鍵・接続情報・クラスタ共通の初期信頼証明を含む登録JSON v3。別端末では所有者が信頼する経路でファイル全体を確認する。AでBの参加を承認し、Bはjoinで既存クラスタと連絡先を確認する。join前や参加証明の受信前はデータ同期できない。CLIのjoinはB自身のpeer.jsonも更新する。

3台目以降も、有効な1台でapproveし、新端末でその端末へjoinする。同期すると他ノードも参加証明と接続情報を学習するため、全組合せの承認は不要。新しく参加したノードで次のノードを承認する前に、同期して自分の参加を確認する。最初の端末の常時起動は不要。

`private-key.der`・`iroh.secret` は交換しない。`admin.secret` は廃止済みで新規ノードは作らず、旧ノードは起動時に削除する。管理プレーンの資格情報は OS のチャネル認証（UDS / SSH）と所有者 SSH 鍵であり、OAuth access token ではない。

起動時にSQLite DBを最新のschema（現在 v25）へ移行する。schema v17は所有者credential・challenge・監査テーブルを追加した。v21は refresh の再送猶予、v22は原本、v23は自己記述編集トークン、v25は検索索引を導入する。編集トークンとrequest receiptには作成時刻を付け、30日より古い行をdaemonが起動時と6時間ごとに回収する。方針導入前の行は削除しない。回収済みトークンでの保存はHTTP 410 `token_expired` を返すので、アプリは取得し直す。同期状態の新しい観測領域は空で作り、過去の同期成功を推測で補わない。既知署名identityのpinは、現に有効な参加者とtrust rootだけを移行時にseedし、鍵を検証できない旧 peer は unknown のまま残す。旧DBの検索索引と項目の版参照は保持している更新から作る。Subscribeの変更履歴には移行後の更新を記録する。schema v4以前から移行した旧クラスタでは、起点にする1台だけを所有者が選び、`run DIR --bootstrap-cluster-root true`で共通の初期信頼証明を作る。他ノードは新しいv3登録でapprove/joinし直す。無署名だった既存Peerを、署名検証鍵を確認せず自動的に他端末へ紹介しない。データ・アプリ資格情報・データcursorは維持する。署名HTTPS（登録v4）は[署名HTTPSのdraft](../../contracts/https-peer-v2-draft.md)を参照する。

## Workerレプリカを追加する

すでに動いているクラスタのfounderで、Workerの登録を承認し、Workerの`/provision`へ渡すmanifestを生成する。Workerの管理APIから`harmion-peer:v1:z:`コードまたは登録JSONを得ておく。

```sh
target/debug/harmion --node ./node-a peer approve ./worker-registration.json
target/debug/harmion --node ./node-a peer provision-manifest ./worker-registration.json --out manifest.json
```

manifestは対象member、root anchor、root-firstのAdmission証明書列、Activeなcontactsを含む公開情報だけで、秘密情報は含まない。対象は先にapprove済みでActiveである必要がある。生成したJSONをWorkerの`/provision`へ`x-harmion-bootstrap`付きでPOSTし、以後は通常の`sync`で同期する。

```sh
target/debug/harmion --node ./node-a sync WORKER_NODE_ID
```

manifestの生成と投入はhost専用のbootstrap操作であり、通常のApp APIからは対象の登録・承認以上の権限を広げない。実CloudflareのTLS・Access配下では、Workerの公開originを登録JSONのoriginに一致させる。ローカルのworkerd検証では`--signed-https-root`で使い捨てCAを追加する。

## Linuxのユーザーサービスとして運用する

所有者が任意で導入するsystemdユーザーサービスと、release build・更新・停止したノードのバックアップ・新しいNode IDでの復元手順は [Linuxの日常運用](linux-service.md) を参照する。ビルドやテストだけでホストへサービスを登録・起動する処理はない。ログアウト後の常駐やlingerは別途所有者が判断する。

### snapshot と時計巻き戻しの復旧

稼働中でも一貫したバックアップを作れる。

```sh
harmiond snapshot ./node-a /backup/node-a-$(date -u +%Y%m%dT%H%M%SZ)
```

snapshot はノードの秘密鍵を含む。編集トークンの封緘鍵は含めず、復元時にノードごとに再生成する。暗号化して別ホストへ置き、復元は
`harmiond restore SNAPSHOT NEW_DIR` で**新しい Node ID** として行う。
詳細は[Linuxの日常運用](linux-service.md#暗号化したオフサイトバックアップ)を参照する。

NTPの後方修正やVM snapshot復元で壁時計が戻り、署名HTTPS Peer v2が503を返し続ける場合は、
daemon停止中にreplay clockをリセットする。保存データとmembershipは変更しない。

```sh
harmiond reset-peer-v2 ./node-a
```

## OAuth・アプリ接続（現行）

ブラウザ OAuth、ローカル OAuth origin/CA、`oauth-provision`、`oauth-register`、`oauth-consent`、管理 Web アプリ（`harmion-admin run`）は [ノード管理の再設計](../core/node-management.md) により廃止した。現行のローカルアプリ接続は、アプリがネイティブの App API（HTTP over UDS）へ `connect-start` を送り、所有者が `harmion tui` または管理 CLI（`harmion connect list` / `connect approve`）で承認し、アプリが `connect-status` → `connect-complete` → `POST /app/v1/oauth-token` で token を得る流れである。詳細は [App API の契約](../core/app-api.md) と [node-management.md](../core/node-management.md) を参照する。

Android SDK アプリだけは別UID制約のため、Binder FD ブリッジ実装まで証明書固定の loopback HTTPS データプレーンを保持する。Android の管理操作は in-process JNI 経由で所有者管理プレーンを使う。

管理 CLI/TUI の例:

```sh
harmion --node ./node-a tui
harmion --node ./node-a connect list
harmion --node ./node-a connect approve CONNECTION_ID
harmion --node ./node-a connect approve CONNECTION_ID --deny
```

初回の所有者登録は daemon 停止中のホストで `harmiond owner-enroll --ssh-key PATH` を実行する。以降の R2 操作は管理プレーン/TUI の確認と所有者 SSH 署名で行う。

## 作成・取得・再送

```sh
printf 'hello\n' > body.txt
target/debug/harmion --node ./node-a content create body.txt ./node-a/create-1.bin note
target/debug/harmion --node ./node-a sync NODE_B_ID
target/debug/harmion --node ./node-b content get CONTENT_ID
```

`content create`の出力に`content_id`と結果viewが含まれる。`content get`の`edit_token`で編集する。

```sh
target/debug/harmion --node ./node-a content edit CONTENT_ID EDIT_TOKEN body.txt ./node-a/edit-1.bin
```

保存要求ファイルは送信前に0600で新規作成される。親directoryも所有者限定（0700等）でなければ拒否する。要求ファイルの上書きはしない。タイムアウトや接続断で成功不明の場合は、同じファイルを再送する。

```sh
target/debug/harmion --node ./node-a content save ./node-a/edit-1.bin
```

再送結果は元の保存時点の結果であり、現在値の取得とは異なる。credential失効・現在の権限も再検査する。

### 属性の非対話編集

`content attr` は現在の Content を読み直して編集トークンと revision を取得し、対象属性だけの差分を `Command::Edit` として保存する。本文・kinds・他の属性は送らないため変更されない。

```sh
target/debug/harmion --node ./node-a content attr list CONTENT_ID
target/debug/harmion --node ./node-a content attr set CONTENT_ID wiki.daily-ext-date 2026-12-03 ./node-a/attr-1.bin
target/debug/harmion --node ./node-a content attr set --json CONTENT_ID user.count 3 ./node-a/attr-2.bin
target/debug/harmion --node ./node-a content attr unset CONTENT_ID wiki.title ./node-a/attr-3.bin
```

値は既定で文字列、`--json` で null・真偽値・数値・配列・オブジェクトを JSON として解釈する。キーは `NAMESPACE.KEY` 形式で、key は `[A-Za-z][A-Za-z0-9_.-]{0,63}` に一致しなければ拒否される。`content create` でも `--attr NAMESPACE.KEY=VALUE`（文字列）と `--attr-json NAMESPACE.KEY=JSON` で初期属性を設定できる。現在の値と同じ set や存在しない属性への unset は保存せず `changed: false` を返す。

保存要求ファイルは送信前に0600で作成する。属性コマンドで要求ファイルを省略した場合は runtime directory の0600ファイルに保存し、出力の `request_file` にそのパスを返す。成功不明時は同じファイルを `content save` で再送する。

## 保存更新の受領確認

保存成功はこの端末への永続化を意味する。別端末への受領確認は、保存結果の `update_id` で別途取得する。

```sh
target/debug/harmion --node ./node-a sync status
target/debug/harmion --node ./node-a sync status --update UPDATE_ID
```

所有者用の読み取り操作で、ネットワーク接続は行わない。Peer ごとの `last_success_at` は最後に完了した自発同期の確認時刻、`last_failure` は最新の試行が失敗した場合の分類と時刻。成功すると失敗表示を消し、失敗しても以前の受領確認は保持する。手動の `sync NODE_B_ID` と自動同期の両方が観測を更新する。

`update_confirmed: true` はそのPeerで当該更新の受領を確認済み。`false` は観測位置が足りず未確認、`null` は更新未指定または有効な観測なし。どちらも未受領とは断定できない。`unconfirmed_local` は確認したログ位置に含まれない更新件数であり、中継更新も含む。初回同期で取得した更新は、次の同期まで未確認に残ることがある。

初回・旧DB移行直後は観測なし。ノード再起動後も確認を保持するが、新しい Node ID でのバックアップ復元先には引き継がない。現在のオンライン状態、第三ノードへの伝播や将来のバックアップを保証する表示ではない。参加・保留状態は `peer list` も確認する。取得権限・各フィールドと失敗コードの詳細は [同期状態のAPI契約](../core/app-api.md#所有者向け同期状態更新の受領確認) を参照。

## 競合と停止

ノードの参加状態は`peer list`で確認する。通常の退役は有効な端末で`peer retire NODE_ID`を実行し、他端末へ同期する。承認元が退役しても、維持対象に入った別ノードの承認は残る。

相互退役や発行元の退役で確認できなくなった退役証明は`pending_retirements`へ出る。対象は`conflict`となりデータ同期を停止する。`sync`が退役・競合エラーを返しても、その前段の管理証明はcommit済みの場合がある。`peer list`で現在の状態を確認する。

独立して有効な端末で、各証明IDに対して次のいずれかを選ぶ。

```sh
target/debug/harmion --node ./active-node peer confirm-retirement CERTIFICATE_ID
target/debug/harmion --node ./active-node peer dismiss-retirement CERTIFICATE_ID
```

前者は新たな有効な退役証明と古い保留証明の却下を原子的に保存し、後者は保留証明だけを却下する。有効な退役証明そのものの取り消しには使えない。相互退役でAを残してBを退役させるなら、Bを対象とする証明を確定し、Aを対象とする証明を却下する。

独立した有効ノードが使えない場合は、新しいNode IDの回復ノードを同じclusterで作り、所有者が次を行う。回復用trustは自動伝播しないため、各対象端末で公開鍵・登録ファイル全体を別経路確認する。

```sh
target/debug/harmion --node ./recovery peer join-recovery ./node-a/peer.json
target/debug/harmion --node ./node-a peer trust-recovery-peer ./recovery/peer.json
target/debug/harmion --node ./node-b peer trust-recovery-peer ./recovery/peer.json
target/debug/harmion --node ./recovery peer approve ./node-a/peer.json
target/debug/harmion --node ./recovery peer approve ./node-b/peer.json
```

回復ノードから双方へsyncして証拠を集め、membersの証明IDを確定／却下した後、もう一度syncする。同期先が保留・退役中ならデータ同期部分のエラーは想定される。状態を見ずに一括再承認して回避しない。詳細は[参加・退役証明の契約](../../contracts/membership-v1.md)を参照。

`content conflicts CONTENT_ID`の`view.edit_token`と本文候補の`versions`を使い、`content resolve CONTENT_ID TOKEN BODY_FILE REQUEST_FILE VERSION_ID...`で明示した候補を置換する。未観測の並行更新は保持する。

削除は`content delete CONTENT_ID TOKEN REQUEST_FILE`。管理`content inspect CONTENT_ID`で削除済みContentを取得でき、`content keep`で削除競合の生存を選べる。`content restore CONTENT_ID TOKEN BODY_FILE REQUEST_FILE`は既知フィールドを置換する操作で、このCLIコマンドは本文しか指定しないため、既知の属性・kindを消す。属性を含む復元はSDKのSaveRequestで全フィールドを明示する。

自ノードからの自動同期は起動時、Contentの新規保存が確定したとき、および周期照合で行う。周期は標準30秒で、`--sync-seconds 1`等で変更できる。署名HTTPSのWorker Peerは独自の周期（標準300秒、`--signed-https-sync-seconds`）で照合し、iroh Peerの周期は変えない。`--sync-seconds 0`では自ノードからの開始は手動操作に限り、署名HTTPS Peerの定期同期も無効になり、復帰監視も起動しない。認証済みPeerからの同期は受け付ける。到達不能なPeerは通常は保存後も最大1時間のbackoffとjitterに従い、状態が変化した時だけstderrへ記録する。SIGINT/SIGTERMで接続taskと同期taskを停止する。再起動後もID・鍵・ログ・cursor・編集token・再送結果を保持する。

### 復帰・ネットワーク変化による再試行

自動同期が有効なら、Linuxでは `CLOCK_BOOTTIME` と `CLOCK_MONOTONIC` の差の増加から1秒以上のサスペンドを推定する。別途、実行間隔が5秒以上空いた場合はプロセス一時停止や実行遅延からの再開ヒントとして扱い、OSのサスペンドと区別する。時刻変更は検知に使わない。

ネットワーク監視はローカルのインターフェース・アドレス・経路の状態変化を通知し、5秒ごとのローカル状態再確認も行う。irohはrelayの新たな接続も通知する。これらは到達可能になった保証ではなく再試行の合図。同じアドレスのまま上流だけが復旧する等、検知できない障害には周期照合を残す。監視を初期化できなくても同期を停止せず、30秒後に監視を再試行する。

ヒントは2秒待って集約し、長いbackoff中でも最大30秒に1回の再試行波を許す。待機中の追加ヒントで期限を延ばし続けず、同期中に届いたヒントは次の1ラウンドに保持する。失敗回数はリセットせず、復旧していなければ通常のbackoffに戻る。同時4Peer・待機順の割り当て・認証と退役検査は維持する。`RUST_LOG=harmiond=info,harmion_runtime=debug,harmion_net_native=debug` でヒントと再試行を確認できる（`harmiond=debug` だけではライブラリのターゲットは有効にならない）。

## 所有者鍵を登録する

所有者鍵は最初だけdaemon停止中に登録する。最初の enrollment は通常の App API に置かず、ノードディレクトリロックを持つ host 専用コマンド（Android は in-process 管理プレーンの credential 0 件時）に限る。`admin.secret` は廃止済みで、旧ノードの起動時にも削除・失効される。

```sh
target/debug/harmiond init ./node-a
ssh-keygen -t ed25519 -C owner
target/debug/harmiond owner-enroll ./node-a --ssh-key ~/.ssh/id_ed25519.pub
target/debug/harmiond run ./node-a
```

`owner-enroll` は SSH 公開鍵の fingerprint と一度だけ表示される回復コードを出力する。回復コードはオフラインで保管する。以降、R2（grant 変更、参加・退役、接続・Provider 承認、Export、OAuth 認可、所有者鍵・enforce）には管理プレーンの所有者確認と SSH 署名が必要になる。

```sh
# 状態と直近の監査
target/debug/harmion --node ./node-a owner status

# バックアップ鍵の追加（端末で承認し、既存鍵で署名する）
target/debug/harmion --node ./node-a --owner-key ~/.ssh/id_ed25519.pub \
  owner enroll ~/.ssh/backup.pub --label backup

# 回復コードで全credentialを置き換える（コードは0600のファイルから読む）
printf '%s\n' 'RECOVERY_CODE' > ~/.config/harmion/recovery-code
chmod 600 ~/.config/harmion/recovery-code
target/debug/harmion --node ./node-a owner recover \
  --recovery-code-file ~/.config/harmion/recovery-code ~/.ssh/new.pub
```

CLI/TUI も R2 に署名する。`--owner-key` または `HARMION_OWNER_SSH_KEY` を指定する。指定がない場合は `~/.ssh/id_ed25519.pub` を使う。Android はアプリ内 UI と Keystore に包んだ所有者鍵で署名する。

FIDO2の`sk-ssh-ed25519@openssh.com`、PIVカード、`ssh-add -c`を使うと、署名ごとのユーザー確認を得られる。パスフレーズをKeychainに入れただけのソフトウェア鍵は、agentがunlock中に無確認で署名できるため、per-useの確認にはならない。`ssh-keygen`が無いホストではR2を拒否する。

同一OSユーザーの任意コード実行はこの仕組みでも防げない。仕様6.3の信頼境界は変わらない。

## ノード名と既定ノード

`~/.local/share/harmion` 配下の `node.json` を持つ directory は、名前で指定できる。
既存の directory を先に探し、なければ `~/.local/share/harmion/<name>` を探す。

```sh
harmion node list                 # main などの初期化済みノード名
harmion --node main node identity      # 名前で指定
harmion node identity             # --node 省略時は main
```

`HARMION_NODE_ROOT` を設定すると名前の探索 root を変更できる。

## 管理 Web アプリ（廃止済み）

`harmion-admin` / `apps/admin` と管理 Web UI、ブラウザ OAuth、`admin.secret` は削除した。管理は `harmion tui` と管理 CLI（同じ管理プレーン、ローカルは UDS、遠隔は SSH stdio ブリッジ）に一本化する。TUI の Content 画面は `/` 検索、`e` 本文編集、`a` 属性/kind 編集、`c` 競合解決、`m` マージ、`d` 削除、`h` 保持、`u` 復元、`i` Content ID 指定復元を提供する。旧管理画面の仕様は [node-management.md](../core/node-management.md) と [ops/admin.md](admin.md) の歴史的記録に残す。ホストの旧残骸は [cleanup-legacy-admin.sh](../../scripts/cleanup-legacy-admin.sh) で整理できる。

## 古いノードバックアップからの復元

停止したノードのディレクトリのバックアップから、受理済みのContent履歴を新しいノードに復元する。手順では復元先に新しいNode ID・ログ世代・鍵を作る。元のNode IDと受領済みログ位置を再利用すると、相手が更新を受領済みと扱うことがある。

```sh
target/debug/harmiond restore ./offline-backup ./restored-node
# Owner credentials and policy do not cross the restore boundary. Re-enroll the
# owner SSH key while the restored daemon is stopped; R2 stays fail-closed until
# then (owner-status reports enforce=true with no credential).
target/debug/harmiond owner-enroll ./restored-node --ssh-key ~/.ssh/id_ed25519.pub
target/debug/harmiond run ./restored-node
```

復元先は未作成のディレクトリを指定する。入力はノードディレクトリのバックアップ。復元するデータは、更新IDを維持した本文・属性・kind・競合・削除を含む受理済み履歴。所有者のcredential・policy・監査チェーン、資格情報、アプリ登録、同期カーソルと参加状態は新しいノードのものを使う。復元直後は `owner_policy.enforce=true`・credential なしで起動するため、grant変更・参加・退役・Export・owner管理はすべて失敗する。`owner-enroll` で所有者鍵を登録してから再開する。OAuthが必要なら新しいノードで設定する。

既存クラスタへは、有効なノードで `peer approve`、復元先で `peer join` してから `sync` する。この同期でバックアップにだけあった更新とクラスタ側にだけあった更新も突き合わせる。有効なノードが残っていない場合でもローカルのContentは復元できる。元クラスタへの再参加には有効な承認元が必要。


## Interpreter

Interpreterはノード内の登録・承認・呼び出し仲介だけを行い、計算は別プロセスのProviderが行う。呼び出し元はContentや編集トークンを押し込まず、Providerは登録元アプリ自身の権限とmanifestの`reads`の範囲でデータを読むか、明示`input`で計算する。契約と上限は[Interpreter v2](../../contracts/interpreter-v2.md)を参照する。

1. Providerアプリは`provide_patterns`（例: `wiki/*`）、呼び出し元アプリは`call_patterns`（例: `wiki/*`）を持つよう、所有者が`issue-app`または`change-grants`で付与する。Providerの`reads`は登録元アプリの`Read<Filter>`の部分集合でなければならない。ワイルドカードは将来追加・更新される名前への委譲としてCLI/TUIとAndroidの承認画面に明示される。
2. Providerアプリは`POST /app/v1/interpreter-register`へv2 manifest（`contract_version: 2`、階層名、`title`、`description`、`reads`、入出力JSON Schema、任意の`examples`/`max_concurrency`/`runtime`）を送る。未占有・自己更新なら`approved`、他アプリ占有名や有効なtombstone名なら`pending`。`ProviderManifest`に`default_timeout_ms`はなく、timeoutは呼び出しごとに指定する。
3. 所有者が `harmion --node NODE_DIR interpreter list` で確認し、`harmion --node NODE_DIR interpreter approve PROVIDER_ID --expected-manifest-digest DIGEST [--replace]` で承認する。`--replace` は同名の承認済みProviderを置き換えるときだけ使い、`expected_manifest_digest` は必須。`harmion --node NODE_DIR interpreter revoke PROVIDER_ID` は登録を`revoked`にし、名前のtombstoneを立てて即時detachする（R2）。統合接続では手順1〜3がversion 3 offerと管理プレーン（TUI/CLI、Androidはin-process）の接続承認にまとまる。
4. Providerは`/provider/v2/connect`へアプリ資格情報付きのWebSocketを開き、`interpreter.attach`に`provider_id`と`manifest_digest`を付けて接続する。1本のWSで複数のProviderを多重化でき、Rust SDKの`ProviderClient`は`attach`・`detach`・`next()`・`succeed`/`fail`を提供する。ノードは20秒ごとにPingを送り、10秒以内にPongが返らないセッションを閉じる。ブラウザProvider用の`interpreter-ticket`/OAuth originは持たない。
5. 呼び出し元は`interpreter-call`へ`provider`名、任意の`provider_id`と`manifest_digest`（クライアントは取得済みの両方をピン留めする）、`input`、`timeout_ms`、`no_cache`、任意の`invocation_id`を渡す。CLIは一覧・定義・承認・失効を管理プレーンで行い、アプリ固有の登録・解除・呼び出し・キャンセルには通常のApp API access tokenを`--app-token-file FILE`（0600）で渡す。

```sh
harmion --node NODE_DIR interpreter list
harmion --node NODE_DIR interpreter describe PROVIDER_ID_OR_NAME
harmion --node NODE_DIR interpreter approve PROVIDER_ID --expected-manifest-digest DIGEST
harmion --node NODE_DIR interpreter approve PROVIDER_ID --expected-manifest-digest DIGEST --replace
harmion --node NODE_DIR interpreter revoke PROVIDER_ID
harmion --node NODE_DIR --app-token-file TOKEN_FILE interpreter register manifest.json
harmion --node NODE_DIR --app-token-file TOKEN_FILE interpreter unregister PROVIDER_ID
harmion --node NODE_DIR --app-token-file TOKEN_FILE interpreter call call.json
harmion --node NODE_DIR --app-token-file TOKEN_FILE interpreter cancel INVOCATION_ID
```

統合接続の承認では `harmion --node NODE_DIR connect approve CONNECTION_ID --replace` とし、置換対象のdigestを固定する場合は `--expected-manifest-digest NAME=DIGEST` を反復指定する。省略時はCLIが現在の承認済みdigestを取得する。`change-grants` や接続承認の内容表示では、ワイルドカードの `provide_patterns` / `call_patterns` が何を委譲するか明示される。

`call.json`の例。`provider_id`と`manifest_digest`は`interpreter-list`/`describe`から取得した値をピン留めする。省略もできるが、登録が変わると409 `interpreter_mismatch`になるため、クライアントは取得した両方を渡す。

```json
{
  "provider": "wiki/transclude",
  "provider_id": "PROVIDER_ID_HEX32",
  "manifest_digest": "MANIFEST_DIGEST_HEX32",
  "input": {"id": "CONTENT_ID", "depth": 2},
  "timeout_ms": 5000,
  "no_cache": false,
  "invocation_id": "INVOCATION_ID_HEX32"
}
```

`input`は256 KiB・深さ128・要素合計32,768以下、App本文は320 KiB以下、`timeout_ms`は100〜120,000 ms（既定10,000 ms）。入力ストリーミングは廃止した。成功応答は必須の`data`と任意の`displays[]`（最大16件。`text/plain`・`text/markdown`、または`encoding:"base64"`の`image/png`・`image/jpeg`・`image/webp`、任意の`partial`・`watermark`）を返す。Providerが未接続なら503 `interpreter_unavailable`、timeoutなら504 `interpreter_timeout`、明示cancelなら409 `interpreter_cancelled`、容量超過なら429 `interpreter_capacity`、入力超過なら413 `interpreter_input_too_large`、不正応答なら502 `interpreter_invalid_response`、ノードの応答組立バッファ超過なら503 `interpreter_buffer_exhausted`を返す。callは冪等ではなく、request receiptはない。TUI/CLI管理プレーンは一覧・定義表示・承認・失効と承認受信箱を提供し、callの入力組み立ては行わない。
## Export

新しい出力ディレクトリを指定して管理者用 CLI から実行する。

```sh
target/debug/harmion --node ./node-a content export ./harmion-export
```

本文は `bodies/`、現在値・候補・削除記録は `metadata.jsonl` に入る。完了後に `manifest.json` が作られる。ディレクトリとファイルの読み書きは所有者に限定する。 [Export v1の形式](../../contracts/export-v1.md)

## 検証

Nixを使う場合は `nix develop` でRust（wasm32 std込み）・node/npm・Pythonが揃う。以下のコマンドはそのshell内で実行する。`flake.nix`・`flake.lock`はgitの追跡対象に含める必要がある。

```sh
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
python3 design_checks/two_process_sync.py
python3 design_checks/restore_process.py
python3 design_checks/admin_process.py
cargo build -p harmion-net-native --example local_relay
python3 design_checks/two_process_sync.py --iroh
python3 design_checks/multi_process_sync.py --iroh
python3 design_checks/membership_process_sync.py --iroh
cargo build -p harmion-net-native --example tls_forward
# deploy/cloudflare/build.sh 済みのWorker成果物と、design_checks/worker_sql のnpm ciが必要
python3 design_checks/worker_daemon.py
```

worker_daemon.py は実`harmiond`のfounderと2台目のdaemonを起動し、Workerの登録コードを承認、`peer provision-manifest`で生成したmanifestをworkerdの`/provision`へ投入する。AからWorkerへのpush、Bの参加とAからのpull、BがWorkerだけから新規recordをpullする経路、A/B再起動、2回目のprovision拒否を確認する。TLSはlocalhostの使い捨てCAで終端し、`--signed-https-root`でそのCAだけを追加trust anchorにする。公開CloudflareのTLS・Access・課金は対象外。

引数なしのテストはHTTPS経路を明示的に選び、一時directoryに独立したdaemonを2つ起動し、CLI経由で分断編集、競合解決中の追加更新、削除競合、クラッシュ後の再送、周期同期、退役を検証する。localhostの待受け権限が必要。

`--iroh`は同じCLIシナリオをirohで実行し、localhostの公式リレーと公開探索なしの設定を使う。irohのIP変更・探索情報更新と直接IP transportなしのリレー同期はRustの`iroh_sync`テストで検証する。実インターネットのNAT環境・公開探索サービスの可用性はこのローカルテストでは検証しない。

multi_process_syncは5台の中継・循環・分断・再起動・周期同期、membership_process_syncは参加・退役の伝播、確認済み子ノードの維持、相互退役の保留・第三ノードの決定、所有者回復、後着退役証明の明示的確定を扱う。どちらも`--iroh`を外すとHTTPS経路を使う。
