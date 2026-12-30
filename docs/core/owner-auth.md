# 所有者認証・承認の改善案

状態: 実装済み（管理プレーンのR2確認・監査とノード検証SSH assertion。WebAuthn/Passkey・OS鍵保管・Cluster Owner・thresholdは設計）
対象: 所有者認証と管理操作の承認
最終更新: 2026-12-30
正となる実装: [crates/node/src/owner.rs](../../crates/node/src/owner.rs)、[crates/node/src/application.rs](../../crates/node/src/application.rs)、管理プレーン [crates/net-native/src/management.rs](../../crates/net-native/src/management.rs)、[crates/net-native/src/management_server.rs](../../crates/net-native/src/management_server.rs)

この文書は実装の根拠と残りの設計を記録する。管理プレーン・管理UI・アプリ認可の現行設計は [ノード管理の再設計](node-management.md) が正本である。

> 2026-12-24: 管理 Web・ブラウザ OAuth・管理サーバーのブラウザセッション・`admin.secret` は廃止した。現行の管理は OS 認証された管理プレーン（UDS / SSH stdio、Android は in-process）、CLI/TUI、ノードが検証する SSH assertion で行う。§2〜§4.5 と §4.8.10 の管理サーバー・ブラウザセッション・旧HTTPヘッダー・`admin.secret` に関する記述は設計当時の記録として読み、現行実装の正は node-management.md とコードを参照する。§4.3.1 の認可transaction分離、§4.8のノード検証、監査、回復は現行実装の根拠である。

## 1. 要約

- メモのB（Owner Key + challenge署名）は方向として妥当。C（Cluster Ownerポリシー）とD（常駐Owner Agentを前提にする構成）は、現時点では採用しない。
- 管理操作は **Owner Approval v1** として R0（読み取り）/R1（内容変更）/R2（権限・信頼・データ持ち出し）に分類し、R2 だけ管理プレーンの所有者確認と所有者 SSH 署名を必須にする。管理 Web・ブラウザセッション・`admin.secret` は廃止し、OS 認証された管理プレーン（UDS / SSH / Android in-process）の所有者プリンシパルと CLI/TUI/Android の確認画面を使う。
- **ノード自身が所有者 assertion を検証する。** OpenSSH の SSHSIG 署名を使い、`ssh-agent`・macOS Keychain・FIDO2 `sk-ssh-ed25519`・PIV カードをそのまま使える。ノードは `ssh-keygen -Y verify` で公開鍵と署名だけを検証し、漏洩した App API 資格情報や管理プレーン接続だけでは R2 を実行できない。同一 OS ユーザーの任意コード実行は、agent を操作できる場合には依然として止められないため、FIDO2/PIV の per-use presence を推奨する。
- WebAuthn/Passkey は管理 Web の廃止で現行構成の対象外とした。GPG/OpenPGP は既存ユーザー向けの任意 backend、Nostr は公開鍵+署名 statement+remote signer という**パターンだけ**を借り、secp256k1 や公開 relay は採用しない。
- クラスタ全体の所有者鍵は作らない。クラスタの変更は既存のmembership署名でノードを認証し、仕様6.3の「承認元ノードに委ねる」モデルを維持する。

## 2. 現状（設計当時のコード確認記録）

以下は 2026-11-28 時点の調査結果。その後の実装状況は §5 を正とする。

| 項目 | 現状 | 問題 |
|---|---|---|
| 管理資格情報 | ノード初期化時に32バイトの`admin.secret`を発行。`bootstrap_admin`の期限は`i64::MAX` | 無期限・ローテーション手段なし。コピーされると恒久的な所有者権限になる |
| 管理UIセッション | 起動リンクは2分・単回。セッションはメモリ内で30分固定 | アイドル期限なし。1セッションが全管理操作を実行できる |
| 管理APIの認可 | Bearerを定数時間比較し、パスごとに`api::dispatch`が操作を実行 | 操作ごとの所有者意思確認がない。セッションを持つ者はUIを経由せず直接呼べる |
| 既存の確認UI | Peer承認などは`/peer-preview`→`/peer-confirm`の単回ticket | ticketは「プレビュー済み」の記録で、所有者が確認した証拠ではない。セッション保持者はpreviewとconfirmを直接呼べる |
| ノード側の主体 | 管理ツールは`Grants::administrator()`を持つ通常のAppPrincipal | 「所有者」はアプリ資格情報と同義。管理権限の拡大・ノード承認・exportを区別しない |
| ノードの秘密 | `admin.secret`、`iroh.secret`（iroh兼membership署名鍵）、`private-key.der`、`oauth-identity.json`が同じ所有者限定ディレクトリに平文で並ぶ | 管理資格情報だけをOS鍵保管へ移しても、ノード署名鍵とTLS鍵は残る。バックアップにも全部入る |
| クラスタ | Ed25519のAdmission証明、trust root、退役、replay対策を実装 | 所有者承認は承認元ノードに委ねる（仕様6.3）。クラスタ全体の所有者主体は存在しない |
| Worker | Cloudflare Access + デプロイ発行Bearer、読み取り専用 | nativeのOS所有者モデルを適用しない別系統。今回の変更対象外 |

## 3. メモの案をそのまま採用しない理由

### 3.1 脅威モデルが一つに混ざっている

メモの目標1〜5は、少なくとも次の別々の脅威を一つの機構で解こうとしている。必要な対策は一致しない。

| 脅威 | 現状の防御 | メモの案 | この提案 |
|---|---|---|---|
| 別OSユーザー | 0600の所有者限定ファイル、証明書固定のloopback HTTPS | Owner Key | 維持 |
| ネットワーク越しの攻撃者 | pinned TLS、Bearer、Host/Origin検査 | Owner Key | 維持 |
| ブラウザセッションの窃取・XSS・CSRF | 30分の全権セッション。UIの確認は強制でない | WebAuthn assertion | R2を端末承認で強制 |
| 同一OSユーザーの任意コード | 防げない（仕様6.3で保証外） | WebAuthnで防げるように読める | 防げないと明記。第2段階は資格情報窃取だけを止める |
| 端末盗難・バックアップ漏洩 | 平文のノードディレクトリ | OS鍵保管 | まずバックアップ暗号化。鍵保管は第2段階以降 |
| 複数端末・複数管理者 | ノード単位の承認 | Cluster Owner | 既存membershipのノード署名 |

特に、WebAuthnは「ブラウザのページが正当な管理UIである」ことを前提にする。管理UIがXSSや拡張機能で乗っ取られていれば、任意のchallengeに署名させられる。パスキー自体がユーザーに表示するのは「localhostにサインイン」であり、操作内容の同意ではない。メモのBはこの点を書いていない。

### 3.2 仕様が決めた委任モデルを覆している

仕様6.3は「ノード追加・アプリ認可は所有者が管理ツールで明示的に承認する。他ノードは信頼済みノードの参加証明を検証し、ユーザーによる承認の確認は承認元ノードに委ねる」と定める。メモの目標1「所有者の承認を、特定のノードのファイルではなく、クラスタのポリシーと所有者鍵で表す」はこれを反転させるが、どの攻撃が防げるようになるのか、なぜ委任では足りないのかが書かれていない。

さらに、仕様ではアプリ認可（grant）はノードローカルで同期しない。grant変更やProvider承認にクラスタ全体の所有者署名を要求すると、次のどちらかになる。

- 署名はするが各ノードは自分のgrantを変えない（クラスタ所有者の意味がない）。
- grantをクラスタで同期する（ローカル認可という現在の設計を大きく変える）。

メモはこの区別をしていない。

### 3.3 既存のmembershipと二重の権威になる

membership v1はEd25519署名、root-firstのAdmission証明列、退役、未確認証明、replay対策、identity pinを持つ。Owner Key + challengeは同じ問題を別のPKIで解くことになる。二つの権威があると、次を決める必要がある。

- 分断中にOwner Policyとmembershipが食い違ったとき、どちらを優先するか。
- ポリシーを同期していないノードをfail closedにすると、オフラインのノードが管理不能になる。メモの目標3「オフラインのノードが後から承認結果を検証できる」と、Cの「同期しないノードはfail closed」は両立しない。
- 所有者の追加・削除・threshold変更の順序を、ノード間でどう決めるか。

メモは「決めていないこと」に一部を挙げるが、実装前に解くべき競合規則としては扱っていない。

### 3.4 WebAuthnが現在の管理UIの構成では動かない

- 現在の管理UIは`https://127.0.0.1:<ephemeral>`で、証明書のSANはIPアドレス。WebAuthnのRP IDはIPアドレスを受け付けない。
- CAのNameConstraintsは`127.0.0.1`だけを許可し、DNS名を除外している。`https://localhost`へ変えるには、leafのDNS SAN、CAのNameConstraints、Hostヘッダー検査、既存CAの再発行・再信頼が必要。
- ポートは毎回変わる。RP IDは`localhost`で固定できるが、originはポートを含むため、検証側は`https://localhost:*`を許可する設計になる。これは別のローカルサーバーが本物の管理UIを装える余地を作るため、セッションとの結び付けが必須になる。
- これらはメモの「セキュリティ上の検討点」に一行も書かれていない。第1段階の前提が未検証。

### 3.5 OS鍵保管とOwner Agentのコスト

- LinuxのSecret Serviceは秘密の保管庫であり、署名APIではない。TPMは常にあるわけではない。macOSのKeychain、WindowsのCredential Manager、Android Keystore、iOS Secure Enclaveで実装が分かれる。
- Owner Agentは新しい常駐プロセスで、ブラウザからAgentへの認証がまたloopbackの認証問題になる。Agentを乗っ取れば署名を代理できる。
- 回復鍵をファイルに置けば、メモが解決しようとした「平文ファイル」の問題がそのまま戻る。thresholdは鍵紛失時のロックアウトを増やす。
- ノードの`iroh.secret`はmembership署名鍵も兼ねる。管理資格情報だけを鍵保管へ移しても、ノードなりすましの鍵は平文で残る。秘密の全体像を扱う必要がある。

### 3.6 移行が未解決

- 既存`admin.secret`ノードで、最初のOwner Keyを誰が承認するか（メモ自身が未決）。
- `admin.secret`をbootstrapと回復に残すなら、恒久的なバイパスが残る。消すなら、鍵紛失時の回復経路を先に作る必要がある。
- メモにはwire形式、保存schema、受け入れテスト、ロールバックがない。

## 4. 提案: Owner Approval v1

### 4.1 原則

1. 信頼の根拠はOSユーザーのまま（仕様6.3を維持）。新しいログイン基盤を作らない。
2. 認証（誰か）と承認（何をしてよいか）を分ける。セッションは「読み取りと操作の提案」まで。
3. 権限・信頼・持ち出しに関わる操作は、操作内容に結び付いた単回の所有者確認を必須にする。
4. 確認はブラウザの外で行う。ブラウザセッションの窃取やXSSだけではR2を完結できない。
5. クラスタは既存membership署名でノードを認証する。Cluster Ownerは作らない。
6. 同一OSユーザーの任意コード実行は防げないと明記する。ノード検証が止めるのは、`admin.secret`やセッションの窃取だけでのR2であり、agentを操作できるマルウェアは止めない。

前提:

- OSアカウント境界は有効。別ユーザーや遠隔の攻撃者は、資格情報なしに所有者限定ファイルやloopbackへ到達できない。
- 同一OSユーザーの任意コード実行は保証外（仕様6.3）。ブラウザは侵害され得るが、ノードと管理サーバーのコードは侵害されていないものとする。
- Ed25519、SSH署名、TLSの暗号が破られない。

### 4.2 操作の分類

| クラス | 対象 | 必要なもの |
|---|---|---|
| R0 読み取り | overview、members、contents、inspect、metrics、connect-list、interpreter-list/describe、peer-preview | 管理プレーン接続（OS peer credential / SSH ログイン認証） |
| R1 内容変更 | resolve、merge、merge-base、node sync、ローカル接続要求の作成 | 管理プレーンの所有者操作 + 監査（通常アプリは自分の grant 内で App API を操作） |
| R2 権限・信頼・持ち出し | change-grants、issue-app、node approve/join/retire/confirm-retirement/dismiss-retirement、connect-approve、interpreter-approve、interpreter-revoke、export、所有者鍵・enforce | 管理プレーン接続 + CLI/TUI/Android の操作確認 + 所有者 SSH 署名 + 監査 |

削除・復元（`resolve`のDelete/Restore）をR1に置くかR2に上げるかは未決とする。履歴は残るが、失いたくない場合はR2にする。所有者 credential の管理のうち2つ目以降の `owner-enroll`、`owner-revoke`、`owner-rotate-recovery`、`owner-enforce` は R2 とする。最初の credential 登録は credential 0 件時の管理チャネル/in-process bootstrapping、`owner-recover` は回復コードと端末確認で行い、所有者 SSH assertion を要求しない（§4.8.10）。

### 4.3 R2の承認フロー

```text
所有者 -> CLI/TUI/Android: 操作（change-grants 等）を選択し、対象・差分・本文を確認
CLI/TUI/Android -> ノード管理プレーン: owner-challenge（operation/target/args hash）
ノード -> CLI/TUI/Android: challenge と canonical statement
所有者 -> 秘密鍵/エージェント/Keystore: statement に SSH 署名（touch/PIN/生体確認を含み得る）
CLI/TUI/Android -> ノード管理プレーン: R2 要求（challenge と signature を付与）
ノード: challenge・署名・本文 hash を検証・消費し、認可 transaction を commit（監査 authorized）
ノード: 操作本体を別 transaction で実行（複数 transaction・外部 I/O を含み得る）
```

- 管理プレーンの接続はノードの OS ユーザー（UDS peer credential）または同じユーザーの SSH ログインで認証される。ブラウザセッションや起動端末確認は使わない。
- CLI/TUI は操作内容を端末へ表示してから `[y/N]` を確認し、`--owner-key` / `HARMION_OWNER_SSH_KEY` / SSH agent / 既定の公開鍵で署名する。TTY がない場合の R2 は拒否する。Android はアプリ内 UI と Keystore に包んだ所有者鍵で同じ statement に署名する。
- `enforce=1` では challenge と有効な所有者 SSH 署名が必須。`enforce=0` でも管理プレーン接続は必要だが、署名確認は省略できる。
- challenge は120秒で失効し、一度だけ使用できる。statement は cluster/node/operation/target/args hash/session/challenge/失効時刻を固定形式で含む。成功時は `owner_audit` へハッシュチェーン付きで `authorized` を記録する。
- 認可 transaction と操作本体は分ける（理由は §4.3.1）。操作本体が失敗しても challenge は消費済みで、再試行には新しい challenge が必要になる。credential が0件の初回 `owner-enroll` だけは challenge を要求しない管理チャネルの bootstrapping 例外であり、2つ目以降の `owner-enroll` は他R2と同じく認可 transaction を先に確定する。

#### 4.3.1 認可と操作本体を一つの transaction にしない理由

R2 の認可は操作本体と別の transaction で、challenge の消費と `authorized` 監査の確定を先に行う。

- 操作本体は一つの SQLite transaction に収まらない。例えば `export` はストリームを逐次出力し、`sync` は Peer とのネットワーク I/O を行う。参加・承認・回復は `ssh-keygen -Y verify` などの外部プロセスを呼ぶ。DB transaction とロックを非同期 I/Oや外部プロセスの間保持しない。
- 本体の失敗で認可を rollback すると、challenge が再利用可能になり、`authorized` の監査記録も失敗時に消える。R2 の「同じ要求への同意を一度だけ消費する」保証と、失敗試行を含む監査を成立させるため、認可は操作の成否から独立して commit する。
- 操作本体は自分の transaction 内で所有者/現在の grant/対象状態を再検査し、受理条件を満たすときだけ変更を commit する。認可は「誰がその操作を同意したか」、本体は「今その操作を実行してよいか」を担当し、責務を分ける。
- 代償は、認可後に本体が失敗した場合も challenge と `authorized` 記録が残ることである。また本体実行前の状態変化は本体側の再検査で拒否される。クライアントは再試行時に新しい challenge を要求する。認可と本体を1 transaction で不可分にできる純粋な単一DB操作に限っても、この二層の責務を崩さない。

### 4.4 管理セッション

ブラウザ管理セッションは管理 Web の廃止により削除した。管理プレーンは OS の UDS peer credential（または SSH ログイン）で接続を認証し、接続をまたぐ追加のブラウザセッションは持たない。R2 は接続の新しさではなく、操作ごとの challenge への所有者 SSH 署名で認可する。将来、別 OS ユーザーからの管理を許す場合だけ、ソケットのグループ許可と管理セッション署名を追加する。

### 4.5 管理資格情報

- `admin.secret` と bootstrap admin app 資格情報は廃止した。新規ノードは `admin.secret` を作らず、admin app 行も持たない。管理操作は OS 認証された管理プレーン（UDS / SSH stdio / Android in-process）の所有者プリンシパルで実行する。
- CLI/TUI と Android の Content 操作は管理プレーンの所有者操作を使う。ローカルアプリは通常の統合接続フローで得た access/refresh token を App API に使う。`harmion` CLI のアプリ固有操作（Interpreter 登録・解除・呼び出し・キャンセル）は `--app-token-file FILE` で通常の access token を明示し、暗黙の管理者資格情報は持たない。
- 旧ノードの `admin.secret` は起動時に削除し、旧 admin app 行は失効・grant 初期化する。管理プレーンへ移行しても通常アプリ・Content・所有者 credential・enforce・監査・membership は維持される。
- `harmion --node DIR owner status` で credential、enforce、回復コードの有無、監査を表示する。所有者鍵の追加・失効・回復は管理プレーンの `owner-enroll`・`owner-revoke`・`owner-recover`、回復コードの再発行は `owner-rotate-recovery` で行う。OS 鍵保管への移動は将来の改善とする。

### 4.6 監査

- 監査はノードDBの`owner_audit`テーブルへ追記する。R2 認可時は challenge 消費と同じ認可 transaction で `authorized` を記録する。操作本体側（revoke/recover/enforce 等）が操作結果を記録する場合も、認可の `authorized` 記録とは別のエントリ・transaction である。操作本体の成否は `result=authorized` とは別である。
- 記録: seq、時刻、actor、operation、target、args hash、credential ID、challenge ID、session ID、result、直前行のhash、entry hash。
- 本文・トークン・秘密・OAuth codeは記録しない。
- CLI `owner status` と TUI の所有者画面で直近の記録と詳細を確認できる。表示一覧は最新32件だけを返すが、`audit_valid` は genesis（seq=1、prev_hash=0）から全チェーンを検証した結果で、連番の連続と各エントリの hash 連結（`prev_hash` が直前の `entry_hash` と一致すること）を確認する。
- 同一ユーザーはDBを書き換えられるため、これは改ざん検知であって改ざん防止ではない。必要なら外部へエクスポートする。
- ファイル出力はExportや外部監査向けに後から追加する。DBを正とする。

### 4.7 クラスタ

- 参加・退役・却下は、承認したノードが既存のmembership署名で証明する。他のノードはActiveなmemberの署名と証明列を検証する。現在の動作を変えない。
- Cluster Ownerポリシー、クラスタ共通の所有者鍵、thresholdは作らない。grant、Provider承認、接続承認はノードローカルである。
- 将来、遠隔管理や複数管理者が必要になった場合だけ、membershipのstatementに任意のowner attestation（ノード署名 + 所有者鍵署名）を追加する。所有者鍵はノード単位で登録し、クラスタ共通の単一ポリシーにしない。分断時の扱いは既存のmembership規則を再利用する。
- CloudflareはCloudflare Access + デプロイ発行Bearerの別系統を維持する。OS鍵保管を前提にしない。

### 4.8 ノード検証の所有者assertion（ノード検証の中核）

目的は「App API 資格情報や管理 UI の表示を偽装できても、R2 を勝手に完結できない」こと。管理サーバーやブラウザではなく、**ノードが署名を検証する**。管理プレーンの呼び出し元だけが検証する構成では、ノード上の別コードや漏洩した接続資格情報で迂回できるため不十分である。

#### 4.8.1 共通の流れ

1. CLI/TUI/Android の管理クライアントが、実行したい R2 の `operation`・`target`・本文の `args_sha256` を管理プレーンの `owner-challenge` 操作で送り、challenge を発行してもらう。
2. ノードは challenge を DB へ保存し、canonical statement を返す。
3. 所有者は statement を SSH 鍵などで署名する。署名の前に、CLI/TUI/Android が操作内容を表示して確認を取る。
4. R2 要求（管理フレームの `challenge` と `signature` フィールド）をノードが検証・消費してから操作本体を実行する。challenge 消費と `authorized` 監査は同じ認可 transaction で確定し、操作本体が複数 transaction にまたがる場合や途中失敗しても消費済み challenge は再実行に使えない。

管理プレーンの要求フレームは `op`・base64url の `body`・任意の `challenge`・`signature` フィールドを持つ。challenge 発行は `op="owner-challenge"`、R2 操作は同じ `op` の要求フレームに challenge と SSHSIG 署名を付ける。旧 `/app/v1/owner-challenge`・`X-Harmion-Owner-*` HTTP ヘッダー経路は削除した。

ノードが検査するもの:

- `operation`と`args_sha256`が実際の要求と一致する。`args_sha256`はノードが受け取った本文バイト列から再計算する。`target`はbodyに含まれる対象を識別する監査用の値で、本文の差し替えはargs hashで拒否する。`session`は監査と相関用であり、認可の根拠ではない。
- 署名が登録済みcredentialの公開鍵で検証できる。SSHSIGに埋め込まれた公開鍵のfingerprintも登録済みcredentialと一致する。credentialが失効していない。
- SSHSIGのnamespaceが`harmion-owner`である。
- statementのcluster IDとnode IDが自分と一致する。

canonical statementは、JSONのキー順に依存しない固定形式にする。

```text
HOA1\0
cluster=<hex32>\n
node=<hex32>\n
operation=<ascii>\n
target=<hex32|->\n
args_sha256=<hex32>\n
session=<hex32|->\n
challenge=<hex32>\n
issued_at=<i64>\n
expires_at=<i64>\n
```

`target`は操作対象（grant変更ならapp ID、退役ならnode ID）。対象がない操作は`-`。`session`は監査相関用の任意値で、現行の CLI/TUI/Android 管理プレーンは通常 `-` を使う。署名後に本文を差し替えると、`args_sha256`の再計算で落ちる。ノードは`target`・`session`を本文から再導出しないので、両者は監査と表示のための値であり、認可の根拠ではない（NA-4）。認可は署名と、challengeを発行した管理プレーン接続（所有者プリンシパル）の同一性で決まる。

#### 4.8.2 第一候補: SSH署名（SSHSIG）

OpenSSH 8.0以降の`ssh-keygen -Y sign`は、秘密鍵ファイルでも、ssh-agentにある公開鍵でも署名できる。OpenSSHのマニュアルは`-f`に公開鍵を指定し、秘密鍵をagentに置く使い方を明記している。これにより次をそのまま使える。

- `ssh-agent`、macOS Keychain、1PasswordなどのSSH agent
- FIDO2の`sk-ssh-ed25519@openssh.com`（署名ごとにtouch）
- PIVスマートカード（PIN）
- gpg-agentのSSH support（OpenPGPカードを含む）

署名はSSHSIG形式で、namespaceによるdomain separationがある。ノード側は`ssh-keygen -Y verify`で検証する。Rustの`ssh-key` crateで検証する案もスパイクしたが、依存を増やさず、署名側と検証側を同じOpenSSH実装に揃える方を採用した。`ssh-keygen`が無いホストではR2をfail closedする。ノードは秘密鍵もagentも持たない。

```sh
# 署名側（管理サーバー/CLIが呼ぶ）
ssh-keygen -Y sign -f ~/.ssh/id_ed25519.pub -n harmion-owner /path/to/statement

# ノード側（登録済み鍵をallowed_signersに入れ、statementをstdinで渡す）
ssh-keygen -Y verify -f allowed_signers -I owner -n harmion-owner -s statement.sig \
  -O print-pubkey < statement
```

設計時点の確認: 手元のOpenSSHで`ssh-keygen -Y sign`→`-Y verify`の往復、namespace不一致の拒否、Ed25519署名が約306バイトであることを確認した。Rustの`ssh-key` 0.6.7でもOpenSSH生成のSSHSIGを検証できることを確認したが、採用は上記の外部検証とした。SSHSIGはHTTPヘッダーに収まる。

採用理由:

- 既存の鍵管理・agent・ハードウェア鍵の資産をそのまま使える。新しい秘密鍵の保管場所を作らない。
- Ed25519は既にrepoで使っている。secp256k1などの曲線を追加しない。
- 署名側はOpenSSHに任せ、ノード側は検証だけを実装する。ノードに署名機能やagent接続を追加しない。
- FIDO2/PIVを使えば、パスフレーズのキャッシュに依存せず、署名ごとのuser presenceを得られる。

注意:

- パスフレーズ付きのソフトウェア鍵をagentやKeychainに入れただけの場合、unlock中はagentが無確認で署名できる。これはper-useのuser presenceではない。`ssh-add -c`の確認、FIDO2のtouch、PIVのPINのいずれかを推奨する。
- `ssh-key` 0.6.7は`ed25519-dalek 2`に依存し、repoの`ed25519-dalek 3`と別バージョンが併存する。ビルドサイズは増えるが型の互換性問題はない。0.7系はpre-releaseなので、最初は安定版を使う。
- `ssh-keygen`が無い環境ではR2をfail closedにする。WindowsはOpenSSHクライアントを任意依存とする。

#### 4.8.3 仕組みの比較

| 方式 | 鍵・署名 | user presence | ノード検証 | 移植性 | 追加依存 | 評価 |
|---|---|---|---|---|---|---|
| SSH SSHSIG | Ed25519/ECDSA/RSA、agent、FIDO2 `sk-*`、PIV | `ssh-add -c`、touch、PIN | `ssh-keygen -Y verify` | Unix/Windows/macOS | 小 | **第一候補** |
| GPG/OpenPGP | RSA/Ed25519/Cv25519、gpg-agent、OpenPGPカード | pinentry、PIN | `sequoia-openpgp`または`gpg` | Unix/Windows | 大 | 既存GPGユーザー向けの任意backend |
| WebAuthn/Passkey | P-256/Ed25519、platform/security key | 生体/PIN、touch | `webauthn-rs` | ブラウザ | 中 | ブラウザUXは最良。origin/CAの変更が前提 |
| FIDO2直接（CTAP2） | P-256/Ed25519 | touch/PIN | `ctap-hid`等 | USB/udev | 中 | SSHの`sk-*`で代替できるため不採用 |
| macOS Keychain / Secure Enclave | P-256 | Touch ID/パスワード | native helper | macOSのみ | 大 | 将来 |
| Windows Hello / CNG | P-256/RSA | 生体/PIN | native helper | Windowsのみ | 大 | 将来 |
| Linux TPM2 | P-256/RSA | PIN | `tss-esapi`等 | TPM必須 | 大 | 将来 |
| Nostr（secp256k1 Schnorr） | secp256k1 | 生鍵はsoftware、NIP-46は端末 | `secp256k1` | relay依存 | 中 | パターンだけ採用 |
| 生のEd25519鍵ファイル | Ed25519 | なし | `ed25519-dalek` | 全OS | なし | 緊急回復のみ |

#### 4.8.4 GPGを第一候補にしない理由

- 検証スタックが重い。`sequoia-openpgp`は大きな依存で、暗号backendの選択も増える。外部`gpg`に頼るなら実行時依存とkeyringの分離が必要になる。
- 署名の正規化、副鍵、失効、keyringの扱いがSSHより複雑。管理認証のために新しい鍵管理を覚える必要がある。
- OpenPGPカードは、gpg-agentのSSH support経由でSSH鍵として使えることが多い。まずSSHで受けられれば、GPG専用backendを最初から作る必要はない。
- GPGを既に使っている所有者のために、`mechanism=gpg`を後から追加するのは可能。ただし最初の実装を二重にしない。

#### 4.8.5 WebAuthn/Passkeyの位置づけ

- ブラウザのUXは最良。ただし§3.4のとおり、現在の`https://127.0.0.1:<port>`とCAのNameConstraintsでは動かない。`https://localhost:<port>`、DNS SAN、CAの再発行・再信頼が必要。
- `webauthn-rs` 0.6.2でノード側の検証は可能。challengeはstatementのhash、RP IDは`localhost`、originは`https://localhost:*`をセッションに結び付けて検証する。
- パスキー同期は端末束縛を弱める。既定は端末内credentialとし、同期パスキーは明示選択にする。
- SSH署名の後に、ブラウザ用の追加mechanismとしてスパイクする。必須にしない。CLIとヘッドレス環境のフォールバックは残す。

#### 4.8.6 Nostrから借りるもの、借りないもの

借りる:

- 公開鍵を所有者identityにする。
- 操作をcanonical statementにして署名する。
- `created_at`と`expiration`に相当する鮮度情報をstatementへ入れる。
- statementのhashをIDとして監査に残す。
- 署名者をクライアントから分離する（remote signer）。

借りない:

- secp256k1 Schnorr。Ed25519で足りる。
- 公開relay。管理認証を第三者relayの可用性・メタデータに依存させない。
- NIP-46のリレー依存と生鍵のsoftware管理。
- 署名イベントの汎用配布。ノードは自分のchallengeだけを検証すればよい。

将来、電話や別端末での承認が欲しい場合は、NIP-46風のremote signerを**認証済みの直接チャネル**で実装する。署名者は要求の要約を表示し、ノードが要約に署名した要求を送る（WYSIWYS）。

#### 4.8.7 enrollment、失効、回復

- 最初のenrollmentは**offlineのhost専用コマンド**で行う。daemonを停止し、`harmiond owner-enroll --ssh-key ~/.ssh/id_ed25519.pub`がDBを直接開いて公開鍵とfingerprintを保存し、`enforce=1`にする。最初のenrollmentを通常のApp APIに置かない。`admin.secret` は廃止済みで、旧ノードでも起動時に削除される。Android はアプリ内の in-process 管理プレーンから credential が0件のときだけ初回登録できる。
- 2つ目以降のenrollmentは管理プレーンの `owner-enroll` で行い、既存credentialのassertionを必須にする。App API からは所有者鍵を登録・追加できない。
- 回復コードを最初のenrollmentで一度だけ表示し、hashだけをノードに保存する。`owner recover`はコード + TTYで全credentialを失効し、新しい鍵を登録する。コードはオフライン保管とする。
- `owner revoke`は既存assertionを必要とする。最後のcredentialの失効は、回復コードがある場合だけ許可する。ロックアウトを避ける。
- 複数credential（ノートPC、FIDO2、バックアップ）を許す。既定は1-of-N。thresholdは将来。
- 管理プレーン接続は OS/SSH で認証されるが、`enforce=1` の R2 は challenge への所有者 SSH 署名がなくては実行できない。
- offline enrollmentはOSユーザーのローカルアクセスを信頼する。同一ユーザーのマルウェアは、この段階でも防がない。

#### 4.8.8 何を防ぎ、何を防がないか

防ぐ:

- 漏洩した App API 資格情報や管理プレーンの接続だけでの R2。
- 署名のreplay、別ノード・別クラスタへの流用、操作・本文の差し替え、失効鍵の使用、期限切れchallengeの使用。

防がない:

- unlock中のagentを使える同一ユーザーのマルウェア。`ssh-add -c`、FIDO2 touch、PIV PINで緩和するが、マルウェアがagentを直接使えるなら同じ。
- 管理サーバーや端末表示を書き換えられるマルウェア。
- 利用者が悪意ある要約を承認するソーシャルエンジニアリング。
- ノード自体の侵害。
- パスフレーズをKeychainに入れただけでper-use確認がないソフトウェア鍵は、実質「持っているだけ」に近い。

同一ユーザーのマルウェアまで考えるなら、別端末のremote signerで要約を表示し、その端末で承認するのが唯一筋の良い方向。ただしノードが署名した要約を送るWYSIWYS、認証済みの直接チャネル、端末紛失時の失効が必要で、将来の課題とする。

#### 4.8.9 trusted display

署名は鍵の所持を示すが、何に同意したかは示さない。署名者のプロンプト（touch、PIN、agent確認）は操作内容を表示しない。そのため、R2では先に管理サーバー/CLIが端末へ要約を表示し、所有者が確認してから署名する。要約はサーバー側で型付きデータから生成し、ブラウザが送った文字列をそのまま出さない。remote signerを使う場合は、署名者側が要約を表示できるよう、ノードが要約に署名した要求を送る。

#### 4.8.10 データとAPI

| テーブル | 内容 |
|---|---|
| `owner_credentials` | id、mechanism（1=ssh）、public_key、fingerprint、label、created_at、last_used_at、revoked |
| `owner_challenges` | id、statement_hash、session、operation、target、args_hash、issued_at、expires_at、used_at |
| `owner_policy` | singleton、enforce、recovery_hash、updated_at |
| `owner_audit` | seq、at、actor、operation、target、args_hash、credential、challenge、session、result、prev_hash、entry_hash |

| API / コマンド | クラス | 内容 |
|---|---|---|
| `harmiond owner-enroll`（offline） | host専用 | 最初のcredentialを登録し、`enforce=1`にする。daemon停止中に実行 |
| `owner-status` | R0 | credential一覧、enforce、回復コードの有無、直近の監査 |
| `owner-challenge` | R0 | R2用のchallengeとstatementを発行。レート制限する |
| `owner-enroll` | 管理 | credential が0件なら管理プレーン経由の初回登録、2つ目以降は既存 assertion 必須（R2） |
| `owner-revoke` | R2 | 既存assertion必須。最後のcredentialは回復コード必須 |
| `owner-recover` | 管理 | 回復コード + 端末確認（所有者 assertion は使わない） |
| `owner-rotate-recovery` | R2 | 既存assertionで回復コードを再発行。旧コードは即時失効 |
| `owner-enforce` | R2 | enforceの切り替え。既存assertion必須。全credentialを失った場合は`owner-recover`を使う |

- 新規ノードは最初の credential を登録するまで所有者操作を要求できない。offline / 管理プレーンの初回登録で `enforce=1` にする。
- R2 の検証と challenge 消費は、操作を実行する前の認可 transaction で行う。操作が失敗しても challenge は消費済みで、再実行には新しい承認が必要になる（理由は §4.3.1）。
- `export` のように複数 transaction・長いストリームにまたがる操作は、認可 transaction で消費する。途中失敗やキャンセルで challenge が消費されたままになるのは許容する。
- SSHSIGは管理プレーンフレームの `signature` フィールドに base64url で載せる。WebAuthn を追加するときは assertion が大きくなるため、JSON 本文の envelope を併用する。

### 4.9 将来の拡張

- 将来の候補: WebAuthn/PasskeyのブラウザUX。§3.4のorigin/CAの変更とスパイクが前提。
- 将来: GPG/OpenPGP backend、OS鍵保管・TPM・Secure Enclave、複数所有者、threshold、鍵ローテーション、遠隔管理。
- ノードの秘密（`iroh.secret`、`private-key.der`）のOS鍵保管・暗号化バックアップ。
- これらは実需要が確定してから設計する。Cluster Ownerを先に作らない。

## 5. 実装順

1. **管理プレーンの R2 分類と操作確認**（UDS/SSH/Android in-process、CLI/TUI の確認、fail closed） — 実装済み。旧管理サーバーの TTY/stdio/deny、ブラウザセッション、admin.secret は廃止。
2. **ノード検証の SSH assertion**（`owner_credentials`/`owner_challenges`/`owner_policy`/`owner_audit`、管理プレーンの `owner-challenge` と challenge/signature フィールド、offline の `owner-enroll`、管理プレーンの追加 enroll/revoke/recover/enforce、`ssh-keygen -Y verify`、単体テスト） — 実装済み。
3. **監査の表示と検証**（hash chain、`owner-status`、TUI 所有者画面の監査一覧と詳細）。外部エクスポートは未実装。
4. **管理プレーンのトランスポート**（UDS peer credential、SSH stdio、Android in-process） — 実装済み。ブラウザセッションは削除済み。
5. **WebAuthn/Passkey のスパイク**（localhost origin、CA、ブラウザ互換性、ノード検証） — 管理 Web 廃止のため現行の前提から外れ、実施しない。
6. **GPG/OS 鍵保管/TPM**は、SSH で不足する具体的な要求が出たときだけ。
7. クラスタの owner attestation は、遠隔管理・複数管理者の具体的な要求が出たときだけ。

## 6. 受け入れテスト

実装済みのテスト:

- `crates/store-sqlite/tests/owner.rs`: 正しい SSH 署名で成功、同一 challenge の再利用拒否、別 body への流用拒否、status の enforce/監査、recovery code の置換と旧 code 拒否。
- `crates/net-native/tests/management_auth.rs`: 初回 enrollment は credential 0 件のときだけ、R2 は所有者署名必須、challenge 単回消費、`owner-enroll` 追加は既存 assertion 必須。
- `crates/runtime/tests/lifecycle.rs`: `admin.secret` を作らない新規ノード、旧 `admin.secret` と admin app の移行時の削除・失効、通常アプリ/Content/所有者/監査の保持、再起動の冪等性、不正な `admin.secret` パスでの起動拒否。
- `crates/net-native/tests/management_protocol.rs`: 管理プロトコルの購読イベント、進捗フレーム、実行中 export のキャンセルと対象不明の false 応答。
- 実プロセス: `harmiond init`→`owner-enroll`→`run`→`owner-status`、PTY 上の CLI `connect-approve`・`owner-enroll`・`export`（確認→SSHSIG→ノード検証→監査）、TUI の承認と全画面、Linux 実ノード E2E と本番コピーでの移行 E2E。

残りの確認項目:

- TTY がない既定で R2 が拒否されること。
- 端末で拒否すると DB が変化しないこと。
- 別 namespace、別 operation/target、別 cluster/node、期限切れ challenge を拒否すること。
- FIDO2 `sk-ssh-ed25519@openssh.com` の公開鍵を実機で検証すること。
- 管理プレーンのキャンセルで実行中 export が停止すること（プロトコルテスト済み）、R2 認可後の操作失敗で challenge が再利用できないこと。

## 7. 未決事項

- 削除・復元を R2 に上げるか。
- 監査の外部エクスポート形式（JSON Lines、Export への同梱など）。
- 既定の署名手段をソフトウェア SSH 鍵にするか、FIDO2/PIV を必須にするか。
- 回復コードと2つ目のバックアップ鍵のどちらを既定にするか。
- offline の `owner-enroll` の UX（`harmiond owner-enroll` か `harmion owner enroll --offline` か）。
- 全 credential と回復コードを失った場合の break-glass（バックアップ復元か、offline reset か）。
- WebAuthn/Passkeyを将来の段階に入れるか、SSHだけで足りるか。
- ノード鍵とバックアップの暗号化を、所有者認証と同じ時期に扱うか。
- Workerの遠隔管理を将来追加する場合の認証（今回の対象外）。

## 8. メモとの関係

| メモの項目 | この提案 |
|---|---|
| A. Node OwnerとCluster Ownerを分ける | Node Ownerは維持。Cluster Ownerは作らない |
| B. Owner Key + challenge署名 | 方向は維持。第2段階でSSH SSHSIGのノード検証として具体化 |
| C. Owner Policy | 採用しない。grantはノードローカル、クラスタ変更はmembership署名 |
| D. Owner Agent / 端末統合 | 必須にしない。SSH agent/FIDO2/PIV/WebAuthnを署名backendとして選ぶ |
| 段階1（OS鍵保管→WebAuthn） | 順序を反転。先にセッション権限の縮小と端末承認、次にノード検証 |
| 段階2（Cluster Owner） | 採用しない。必要ならmembership上の任意attestationとして後付け |
| 段階3（threshold） | 実需要が出るまで保留 |

## 参照

- [所有者認証の将来設計メモ](owner-auth-memo.md)
- [仕様 §6.3 所有者とローカル管理の信頼境界](requirements.md#63-所有者とローカル管理の信頼境界)
- [実装全体レビュー](../records/implementation-review.md)
- [引継ぎ](../records/handoff-2026-11-20.md)
