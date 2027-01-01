# 実装全体レビュー

確認日: 2026-11-18。基準は `e8171cf`。以降の変更と検証結果は台帳の該当項目に記録する。仕様の出典は[specification.md](../core/requirements.md)、API契約は[app-api.md](../core/app-api.md)。会話・設計文書の照合は[review.md](review.md)を参照。

指摘を直した場合も項目を残し、状態・修正・検証根拠を更新する。初期仕様の未実装は残作業として扱う。従来の「残す」「維持」は基準時点での判断であり、今後の変更に対する承認を表さない。

## 実装とレビューの進め方

仕様で定まっている動作を単位として実装し、差分・既存動作への影響・検証結果を提示してレビューを受ける。仕様に沿う実装に必要な判断が未確定の場合、判断が必要な箇所で作業を止め、選択肢と影響を所有者に確認する。

- §9.3 のローカル保存後の同期は R16、復帰・ネットワーク変化・iroh relay再接続の同期ヒントはR27に記録する。相手の更新通知は未実装。
- §6.1 の Query は条件と参照評価器を R17、保存層の検索を R18、固定スナップショットと App API・SDK への接続を R19 に記録する。Subscribe は R20 に記録する。
- §6 のnative OAuthはR22、§4.3・§5 の標準解決ツールとローカル管理 Web アプリはR24に記録する。§7 のInterpreterはnativeのv1初期スライスをR52に記録する。§9 のCloudflareノードは実装・デプロイ済み（R33〜R51。残りは[cloudflare.md](../core/cloudflare.md)）。[未解決の設計論点](review.md#4-残る境界注意点新たな確定仕様ではない)

## 確認範囲

domainの更新受理・projection・属性値、protocolのrecord/App/Peer codecとJSON view、nodeの認可・保存・membership・replication、SQLite transaction/schema、HTTPS/iroh adapter、SDK、daemon lifecycle/周期同期、CLI、既存テストと2プロセス検証を読んだ。外部依存の全ソース監査、全OSでの実行、実インターネットのNAT/公開リレー試験は含めない。

## 仕様との対応

| 仕様 | 現状 | 根拠・不足 |
|---|---|---|
| §3 Content、項目別原子保存、固定編集元 | 実装 | `domain::{Graph,ContentSnapshot}`、`node::application::save`。tokenは保存済みbasisを復元する |
| §3.2 複製状況の確認 | 所有者向け実装 | `sync-status` は成功ラウンドで確認したPeerの受領位置、最後の失敗分類と時刻、更新IDの受領確認を返す。現在オンラインとは断定せず、一般アプリの保存結果単位の照会は未公開。R26参照 |
| §4 競合・削除・keep/restore | Coreと標準解決ツールを実装 | `Graph::accept/project`。Webで本文比較・編集、属性/kind選択、三者マージ案、削除と復元を扱う。R24参照 |
| §5 全履歴保持・管理向け取得 | 実装 | 不変recordを保持。管理トークンの候補に対する共通本文版と、削除済みContentの復元候補を取得できる。R24参照 |
| §6 Query/Subscribe | native App API・Rust SDKを実装 | R17〜R20参照。固定結果のページ取得、初回取得、変更の再開、再認可、キャッシュを実装 |
| §6 Read/Write/Manage権限 | 実装 | `node::access/application`。grant/credential/token/request_resultは同期対象外 |
| §6 OAuth | native実装 | R22参照。HTTPS、登録、所有者承認、PKCE、refreshと失効。ブラウザでCAの設定が必要 |
| §6 OS所有者保護 | Unix実装、Linux検証 | `local::ProtectedDir`。Windows/Androidの保護・lifecycleはない。同一OSユーザーを信頼する前提は仕様と一致 |
| §7 Interpreter | native v1初期スライスを実装 | 登録・承認・Provider WebSocket・list/describe/call/cancel・SDK/CLI/管理UIの一覧・承認。R52参照。遠隔実行・自動起動・サンドボックスは対象外 |
| §8 参加・退役の伝播 | 実装・検証済み | 共通の初期信頼証明、署名付きAdmit/Retire/Dismiss、管理ログ・保留・所有者回復。R01参照 |
| §8 古いノードバックアップからの復元 | native 実装 | 新しい Node ID で Content 履歴を復元し、有効なノードから承認を受けて再参加する。R23参照 |
| §9 端末間iroh・通信と意味の分離 | 実装、検証範囲限定 | `sync::PeerTransport`とHTTPS/iroh adapter。ローカルIP変更、リレーのみ、独立2プロセスを検証 |
| §9 同期契機 | 部分実装 | 起動・周期・手動・ローカル保存（R16）に加え、Linuxの復帰推定、実行再開、ネットワーク構成変化、iroh relay接続を同期ヒントにする（R27）。相手の更新通知と全OSの復帰検知は残る |
| §9 Cloudflare | 実装・デプロイ済み（`hub.satler.dev`） | Worker/DO adapter、Peer v2、管理UI、provisioning、outbound（R33〜R51）。Cloudflare Access・TLS終端・secret配布は運用済み。DO起動時の全履歴検証、管理APIのrate limit、DOのタイムトラベル復元、nativeのPeer v2入口配線、課金・quotaの実測は未実施 |
| §10 Export | ネイティブ App API・管理CLI実装 | R21参照。本文、通常値、競合候補、削除記録を固定時点で出力 |

## 指摘・暫定対応の台帳

### R01 — 参加・退役が伝播せず、全組合せで手動承認が必要

- 種別: 仕様との差異／未実装。優先度: 高。状態: 修正済み。
- 修正前: `crates/node/src/membership.rs`の`approve/retire`は`tx.put_peer`のみ。`protocol::PeerCommand`にmembership交換がなかった。
- 影響: AがCを承認してもBはCを認証できない。AがCを退役させてもBはCを受け入れ続ける。現在の2ノードテストの相互approveはこの不足を露呈させない。
- 完了条件: 署名された参加・退役情報の保存と検証、既知の信頼関係からの伝播、受信順序に依存しない退役、承認元退役による連鎖失効の防止、3〜5ノードと再起動の実証。単純なpeers表コピーや「最初に届いた鍵を採用」で埋めない。
- 決定済み: 退役時の確認済み承認を維持し、未確認分は有効なノードで再承認。相互退役は競合として保留し、第三ノードまたは所有者が確定する。
- 修正: canonical HMC署名証明、SQLite schema v5の独立管理ログ・cursor・trust、共通起点のjoin、管理情報を先に交換するPeer経路を実装。元証明を確認できなくなった退役は保留し、有効な第三者が確定／却下する。既存のデータ同期は毎操作で双方の現在の参加資格を確認する。
- 回復: 独立した有効ノードがなければ、新しい回復鍵を各端末の所有者が明示確認する。ローカルな回復trustを、通常の証明転送で自動的に他端末へ昇格させない。
- 設計根拠: [membership-design.md](../core/membership.md)、wire・意味の契約は[membership-v1.md](../../contracts/membership-v1.md)。データの5ノードテストと管理情報の実プロセステストを分け、手動の全組合せ登録で伝播を装わない。

### R02 — 到達不能なPeerが他のPeerへの同期を待たせる

- 種別: 複数台で露呈する実装制限。優先度: 高。状態: 修正済み。
- 修正前: `apps/daemon/src/main.rs::periodic`が全Peerを逐次awaitし、`net-native::sync::sync_once`がSharedStore全体のsync mutexをラウンド終了まで保持していた。
- 影響: irohの接続失敗1件が最長30秒の待ちを作り、別のオンライン端末も待っていた。
- 修正: 同一Peerの自発ラウンドだけを直列化し、周期同期は最大4ラウンドを並行実行する。DB transactionの短い排他は維持。タスク終了時に接続処理も破棄し、Peerごとの再試行時刻とログ抑制を維持する。
- 検証: `sync_transport::an_unresponsive_peer_does_not_lock_out_another_peer`で永遠に返らないPeerと別Peerの同期を同時に開始し、後者が進むことを確認。`design_checks/multi_process_sync.py --iroh`では5実プロセス中1台停止中にも、別経路で周期同期が進み、停止台の再起動後に追いついた。
- 残る制限: 固定highは更新流入によるラウンド延長を防ぐが、履歴ページ数に比例した全体時間は制限しない。DBを共有するため、重い再projectionの影響はR03として残る。

### R03 — 保存・同期データ処理の全ログ再読込

- 状態は主要経路を修正済み。保存と同期受理は対象Contentの履歴だけを読み、update IDの重複をSQLiteの一意索引で検査する。同期の上限位置とページは受理ログの位置から求め、件数・バイト上限内のレコードだけを読み出す。
- 同じローカルデバッグビルドの測定で、約500件蓄積時の保存中央値は約61 msから約4 ms、差分ゼロの同期は約294 msから約184 msになった。本文は4 KiBで、端末間の実容量や長期運用の上限は未測定。
- R31でschema v7以降の起動時検査もContent単位の逐次検証にした。全レコードの検証は省略せず、参加状態の再構築、単一Content内の長い履歴、schema v6以前からの移行の全Graph保持は残る。全履歴は保持する。

### R04 — JSON返却を全生成してからサイズを制限する

- 保存応答は修正済み。本文と属性を別々に保存して表示が8 MiBを超えると、コミット済みにもかかわらず保存も再送もHTTP 413になっていた。現在はHTTP 200で元の更新IDと `saved: true` を返す。表示が上限を超える場合は `view: null` と `view_error: "response_too_large"` を返す。[App HTTPSテスト](../../crates/net-native/tests/app_https.rs)
- 応答生成と失敗した取得のtoken増大はR28で改善した。`app::response`は書込み前に8 MiB上限を検査し、`application::get/read_conflicts`は認可後・token発行前に借用したsnapshotから全応答のサイズを計測する。
- 各recordが1MiB以内でも、属性・競合候補の集合は8MiBを超え得る。現在はその取得を新しいtokenを保存せず拒否する。ただし全snapshotの再構築と、単一Contentの履歴読込みによるメモリ・CPU使用は依然として残る。
- 解消条件: 読出し集合・候補のページング/予算、JSON生成時の上限。保存済みデータを切り捨てて成功応答にする回避は禁止。
- QueryとSubscribeは項目ごとに借用したviewを上限付きの書き込み先へ符号化してサイズを計測し、入る分だけをページ・通知に追加する。get・conflicts・inspectも生成前にサイズを計測するが、一括取得のため大きな1件をページ取得する機能はまだない。

### R05 — 正確な数値と任意objectキーのJSON往復

- 種別: SDKのデータ変形不具合。優先度: 中。状態: 修正済み。
- 根拠: `protocol::app_view`はserde_jsonのarbitrary_precisionを使用し、SDKもserde_json::Valueへparseする。domainが許す任意キーとライブラリの予約表現の衝突を未検証だった。
- 再現: `protocol/tests/app_view.rs`でそのキーを持つobjectが数値123へ変わることを確認。
- 修正: JSON wireは変更せず、`protocol::decode_app_json`がraw tokenのobject/array構造を先に読み、SDKがそれを使用する。キーを拒否・改名せず、正確な数値も維持する。同じ再現テストが通過。

### R06 — HTTPS Peerは固定SocketAddrと自己署名証明書を前提

- 種別: Cloudflare経路の暫定実装。優先度: 中。状態: 残す。
- 根拠: `peer::approve/exchange`はSocketAddr parseと相手leaf固定。`TlsIdentity`は自己署名で`harmion.local`を使用する。
- 影響: 任意HTTPS URL・DNS・Cloudflare入口のnode本人確認を扱っていない。native間の検証経路として使えるが、Workersへそのまま接続できるとは主張しない。
- 解消条件: WorkersホストとHTTPS認証の実装を合わせて検証。証明書検証を無効化する回避は禁止。

### R07 — App APIの実装形式は当初のHTTP/WS・JSON-RPC候補と異なる

- 種別: 明示した設計変更。状態: 維持。
- 根拠: loopback HTTPS、POSTの固定route、保存HRQ binary、明示JSON view。Origin付き要求を拒否する。
- 理由: native管理CLIを先行し、ポート再利用時の資格情報漏洩を防ぐため証明書を固定。architecture/app-apiに差を明記済み。
- 制約はnative App APIに適用する。OAuth認可にはR22の別のHTTPS入口を使う。App APIのブラウザ直接呼び出しとWSは未実装。

### R08 — 管理CLIは本文中心で、一般アプリSDKも薄い

- 種別: 未実装／暫定UX。状態: 残す。
- 根拠: CLIのedit/resolve/restoreはBodyを直接入力する。既存のrestoreは省略した既知属性/kindを消す。R24でCLIの候補選択と共通祖先取得、およびWebでの型を保持する復元を追加した。SDKの個別Contentの取得結果はJSON Value。型付きQuery要求、購読の状態管理とキャッシュはR19・R20で追加。
- 影響: Coreの属性/kind操作が存在しても、標準ツールで全操作できるわけではない。restoreの省略値を保持するようCoreの意味を変えて隠さず、現在の制約をhelp/手順に明記する。

### R09 — エラーの診断情報がAPI境界で失われる

- 種別: 暫定実装。状態: 一部改善、一般のエラー応答は残す。
- R26で所有者向け同期状態に、最後の失敗の限定codeと時刻を保存・公開した。過去の受領確認と失敗を分離する。HTTPエラー応答やSDKの一般エラー型は変更していない。
- 根拠: SDKは非200を`Http(status)`のみへ変換、AppはPeerの拒否理由を`peer_unavailable`へまとめる。irohの不正frame/認証失敗は接続close。
- 影響: 運用時に不正データ、退役、到達不能を区別しにくい。同期記録をACK済みにすることはないが、仕様§9.3の理由付きエラーの公開は不十分。
- 解消条件: 秘密情報を含めない構造化codeとcause、同一エラーのログ抑制、CLI表示を整理する。

### R10 — tokenと再送結果が無期限に増える

- 種別: 寿命契約未確定の暫定保存。状態: 残す。
- 根拠: `mint_token`はgetごとにinsertし、schemaにexpiry/GCがない。request_resultsも削減しない。
- 影響: 長期運用のDB増大。token再利用・request_idの冪等性が仕様なので、任意TTLで黙って消す修正はしない。期限/再取得/再送保証を定めてから削減する。

### R11 — 公開リレー・探索の標準利用と実環境の未検証

- 種別: 運用設定／検証範囲。状態: 明示済み。
- 根拠: `iroh_peer::bind`の標準はN0。自前relayと`--discovery none`あり。テストはloopback IP変更・公式ローカルrelay・公開探索なし。
- 制約: 公開探索や実NAT、relay長期障害の保証はない。設定可能というだけで全経路検証済みとしない。

### R12 — 過去の進捗文書に未完了表記が累積している

- 種別: 文書保守。状態: 修正済み。
- 根拠: `implementation-progress.md`は過去時点の未実装項目を履歴として残し、その下へ完了記録を追加する。`contracts/peer-v1.md`にも独立2プロセス未完了の古い記述がある。
- 対応: 過去の進捗文書に履歴であることと現状台帳へのリンクを明記。Peer契約の独立プロセス検証・周期駆動・鍵導入に関する古い未実装表記を更新した。

### R13 — 退役済み鍵からの後着証拠による保留と可用性

- 種別: 採用した信頼モデルの制約。状態: 明示して残す。
- 根拠: 信頼済みの経路に結び付く未却下の退役証明は、発行元の権限を確定できなくても対象を保留する。未知の自己署名だけでは保留を作らない。
- 影響: 正当な分断中の証明と退役鍵で後から作られた証明を署名・時刻だけでは区別できないため、既知の退役鍵によって手動判断が必要になる可能性がある。保留中は新たな管理承認とデータ同期を止める。可用性妨害まで防ぐ合意プロトコルとは呼ばない。
- 理由: 発行元が退役した際に対象を自動復活させないというユーザー決定を満たすため。管理証拠だけの交換を許し、データアクセスへ昇格させない。元の仕様が未確定だった部分を明示した決定であり、到着順で隠すworkaroundにはしない。

### R14 — 接続先変更の順序付き伝播は未実装

- 種別: 発見・経路管理の不足。状態: 残す。
- 根拠: 参加証明は初回の経路情報を持つが、既存Peerのendpointは受信した過去証明で上書きしない。所有者の再approveではローカルな経路を更新できる。
- 影響: irohのIP変更はEndpoint IDと探索で扱えるが、公開探索なしでリレーURL自体を変更した場合は各接続元の情報更新が必要。旧い証明の再送で新しい経路を巻き戻さない一方、routeの署名付き世代管理・gossipは実装していない。
- 解消条件: 本人確認鍵の変更と分けた経路広告・世代・再送規則を実装し、接続先の更新順序を入れ替えて検証する。

### R15 — 管理要求には保存要求と同じ再送receiptがない

- 種別: 管理APIの未実装契約。状態: 残す。
- 根拠: Content保存はrequest_idと元のreceiptを保持するが、approve/retire/保留の確定・却下はその仕組みを共用していない。Peer経由の署名証明の再送はIDで冪等。
- 影響: 管理CLIの応答を失った場合、再実行で証明が追加されたり、既に解決済みのため拒否されたりする。元の応答を必ず再取得できるとは主張しない。membersで反映状態を確認する必要がある。
- 解消条件: 管理要求のrequest_id・固定観測範囲・元receiptの契約を定めて永続化する。署名証明のネットワーク再送と、所有者操作の再実行を混同しない。

### R16 — ローカル保存が次の周期照合まで同期を起こさない

- 種別は仕様 §9.3 の同期契機の不足。状態は実装済み。セルフレビューで見つけた割り当ての問題も修正済み。
- 修正前は、daemonの自動同期が保存確定を受け取る経路を持たなかった。
- AppのContent保存で新規更新がコミットされた後、DB workerからdaemonの自動同期を起こす。同一要求の再送は元のreceiptを返し、認可・保存に失敗した場合も同期シグナルは発行しない。
- 複数のシグナルをまとめ、同期中の追加保存はPeerごとの次回ラウンド候補にする。到達不能なPeerのbackoff、同一Peerの直列化、`--sync-seconds 0`の手動同期モードは従来どおり。保存の応答はローカル永続化で返す。
- 確認箇所は [daemonの自動同期](../../apps/daemon/src/main.rs)、[Appの保存経路](../../crates/net-native/src/app.rs)、[保存トランザクション](../../crates/node/src/application.rs)。
- App HTTPSテストで新規保存の通知と、同一要求の再送・request ID衝突・書込権限不足で通知が発生しないことを検証した。[App HTTPSテスト](../../crates/net-native/tests/app_https.rs)
- 2つの実daemonを使い、起動ラウンドで最初のContentが届いた後、自動同期周期が120秒の発信元で別のContentを保存した。受信側の自発同期を無効にした構成で、HTTPS・irohとも15秒以内に2件目が届いた。[実プロセス検証](../../design_checks/two_process_sync.py)
- 5つの実daemonを使う既存検証もHTTPS・irohの両方で通過した。分断中の編集、中継、後着競合、クラッシュ再起動、1台停止中の自動同期と停止台の追従を確認した。[5プロセス検証](../../design_checks/multi_process_sync.py)
- ワークスペースのRustテスト78件、Clippy、fmt、codec fixture、Pythonの意味モデル492順列が通過した。
- セルフレビューで、保存が続き同期候補が5件以上あると、Node ID順で毎回先頭から4枠を割り当てるため、後方のPeerが実行されない場合を確認した。退役済みPeerの経路も管理証明の交換用に保持するため、有効ノードが5台以内のクラスタでも候補が5件以上になり得る。
- 修正後は実行可能なPeerを待ち行列に追加し、空いた枠を待機順で割り当てる。daemonの回帰テストで、4枠が埋まった状態で保存が続いても5番目のPeerが次の枠を取得すること、同期失敗後は保存があっても再試行時刻まで待つことを確認した。[スケジューラとテスト](../../apps/daemon/src/main.rs)
- 割り当て修正後のRustテスト80件、Clippy、fmt、HTTPS・irohの2プロセス検証が通過した。

### R17 — 型付きQuery条件の評価

- 対象は仕様 §6.1 の条件評価と §6.2 のRead Filter。状態は評価器を実装済み・セルフレビュー済み。
- protocolに型付き条件を定義し、nodeで通常表示のkindと属性を評価する。数値は正確な10進値で比較する。文字列の比較順、型が異なる場合、不在と`null`、空の論理条件と配列条件を契約に記録した。[条件の評価](../core/app-api.md#条件の評価)
- getとQuery評価器で読み取り可否の判定を共有する。削除済みContentを除き、現在のRead Filterを条件とは独立に適用する。削除競合では生存側の通常値で判定する。
- テストでは数値の指数境界、等値と大小比較、配列の順序と重複、不在と`null`、kindの通常値による認可、削除と編集の競合を確認した。[評価器のテスト](../../crates/node/tests/query.rs)
- ワークスペースのRustテスト83件、Clippy、fmtが通過した。
- Contentの最終編集時刻を通常表示の項目版から求め、UTCマイクロ秒の大小比較を条件に追加した。選ばれた属性のunsetとkindの非所属も含む。通常表示から外れた版や削除・keepの時刻は集計対象外。domain・nodeのテストとワークスペース全ターゲットのClippy、fmtが通過した。[条件の評価](../core/app-api.md#条件の評価)
- セルフレビューで、時計のずれにより後継版の時刻が前の版より古い場合に、最終編集時刻が戻ることを確認し、API契約に追記した。時刻条件はRead Filterと削除状態の判定を通過した後に評価する。ワークスペースのRustテスト84件が通過した。
- 保存アダプタでの検索はR18・R19、Rustの単一Snapshot判定を使う購読の変更処理はR20に記録する。[保存アダプタの設計](../core/architecture.md)

### R18 — native SQLiteでのQuery実行と検索索引

- SQLite schema v6は通常表示からkind・属性・配列要素・最終編集時刻の索引を生成する。旧DBは保存済み更新を検証し、同一トランザクションで索引を再構築して移行する。
- ローカル保存と同期受信は、受理ログと同じトランザクションで変更されたContentの索引を更新する。削除確定で検索対象から外し、復元で戻す。同期受信で同一Contentの更新が同じページに複数ある場合は、そのページの最終状態を索引に反映する。
- SQLiteの保存アダプタが型付き条件とRead Filterをパラメータ付きSQLに変換し、絞り込み後にContent ID順で件数を制限する。数値の大小比較は正確な10進数と等価なバイト順を使う。[SQLiteでの実行](../../crates/store-sqlite/src/query.rs)
- 参照評価器との一致、Read Filter適用後の件数制限、既存DB移行、受信した削除と復元、ローカル保存と同期受信それぞれのロールバックをテストする。検索自体は受理ログを読み込まない。更新受理時の全ログ再読込は R03 に残る。
- ワークスペースのRustテスト87件、Clippy、fmtが通過した。
- この保存操作の結果は同一トランザクション内の現在値に基づく。複数のAPI呼び出しをまたぐ固定結果の公開経路は R19 に記録する。

### R19 — 固定Queryのページ取得

- schema v7で現在の編集元とContentごとの受理ログを索引化する。API開始時の条件とRead Filterで選んだID・編集元をSQLiteに固定し、後続ページでは候補Contentのログだけを読む。
- 不透明カーソルをアプリと固定結果に結び付ける。版の再構築と編集トークンの発行は、最新の認可と固定時の可視状態を確認するトランザクション内で行う。期限、同時に保持する結果の数、版参照の総量、応答のバイト数を制限する。
- HQU v1要求、App HTTPS、Rust SDKのページ取得を接続した。固定版の再構築、継続時の再認可、編集元の保持、別アプリへのカーソル流用拒否、期限経過、再起動後の継続をテストする。[ネイティブのQuery](../core/app-api.md#ネイティブの-query)
- ワークスペースのRustテスト89件、Clippy、fmtが通過した。
- セルフレビューで、多数のRead kindをSQLの個別パラメータに展開するとドライバの上限に当たることを確認した。開始時の認可には保存済みのgrantをSQLで結合し、33,001件のkindを含むgrantで回帰テストした。

### R20 — 変更購読と再開

- schema v8で、Contentの検索索引と同じトランザクションに変更位置を記録する。ログを4096件に制限し、認可変更にはアプリごとの世代を設ける。初回の固定結果と変更履歴の基準点を同時に確定する。
- App HTTPSで開始・再開・終了を実装する。待機中はローカル保存、Peerからの受信、grant変更で起こす。通知には購読内の順序を付け、再開時は最新の可視状態で作り直す。見えていた項目が権限外になった場合はIDだけを返す。
- SDKは初回完了までキャッシュを仮状態にし、通知を適用してからカーソルを更新する。セルフレビューで、初回中に非同期要求がキャンセルされた場合も仮状態を破棄するよう修正した。古い通知による巻き戻しを回帰テストで確認する。
- 期限・再起動・grantの変更・変更履歴の保持超過では `reset_required`。資格情報を失効させた場合は HTTP 401。Cloudflare側は別途保存・ホストアダプタを実装する。[ネイティブのSubscribe](../core/app-api.md#ネイティブの-subscribe)
- 検証では、初回取得中の複数編集の集約、応答再取得、kind変更でのIDのみの削除通知、同じ値に戻したgrant変更、保持範囲超過、初回確定までのSDKの仮状態、順序の逆転、Peerのpushとpullによる待機解除、ノード再起動後のresetを確認した。[SQLiteの購読テスト](../../crates/store-sqlite/tests/application/subscription_query.rs) [HTTPSのPeer同期テスト](../../crates/net-native/tests/https_sync.rs)
- 最終確認でRustテスト94件、Clippy、fmt、HTTPS・irohの実daemonの2プロセス同期検証が通過した。

### R21 — 所有者向けExport

- CLIは新規の所有者用ディレクトリに本文とメタデータを書き、転送終端を確認した後にマニフェストを公開する。対象範囲、各レコードの意味と、出力の読み方を [Export v1](../../contracts/export-v1.md) に記録した。
- 起点の受理ログ位置を固定し、Contentごとに索引から履歴を読み出す。取得単位で管理者権限を再確認し、DBの排他中にネットワークの読み手を待たない。
- 保存された削除記録は復元済みの操作も含む。通常表示から外れた解決済み本文、認可・資格情報、同期の運用状態は出力範囲外。
- 実daemon・CLIで、合計8 MiBを超える転送、UTF-8本文のバイト一致、未解決候補と削除記録、所有者用の権限、既存出力先の保持を確認した。Rustテストでは出力開始後の編集の隔離、権限失効、終端の欠落・件数不一致、属性の精度を検証した。[実プロセス検証](../../design_checks/export_process.py)

### R22 — native OAuth

- 所有者が登録したnative public clientをAuthorization Code＋PKCE S256で認可する。既存管理資格情報で発行した単回リンクにブラウザの承認を結び付け、OAuthではRead・Writeを付与する。
- OAuthは別のloopback HTTPSリスナーで提供し、初期状態では無効。所有者は専用CAをブラウザとトークン交換クライアントに登録する。CAの署名鍵はサーバー証明書の発行後に破棄する。[有効化と更新の手順](../ops/native-quickstart.md#oauthを有効にする)
- SQLite schema v9にノードローカルの登録・認可・資格情報を格納する。コードとrefreshの単回消費、再利用時の系列失効、grantの再承認をトランザクションで処理する。SDKは取得済みaccess tokenで既存App APIへ接続できる。
- 実daemon・CLIで、未信頼CAの拒否、正しいCAでのHTTPS、承認と拒否、不正Origin・redirect・PKCEの拒否、kind権限、再起動後のrefresh、再利用・縮小・管理者失効を確認した。RustのSQLiteテストでIPv6 callback、期限、旧schemaからの移行を確認した。[実プロセス検証](../../design_checks/oauth_process.py)
- 一時Firefoxプロファイルに専用CAを登録し、HTTPSの認可画面を表示して承認し、loopback callbackで受け取ったコードをトークンに交換できた。ほかのブラウザとOAuthクライアントライブラリの互換性は未検証。

### R23 — 古いバックアップ復元時のログ位置再利用

- 古いノードディレクトリを元の Node ID のまま起動すると、新しい保存が相手の受領済みログ位置に入り、同期成功後も相手へ届かないことを2ノードで確認した。
- 仕様§8に従い、`harmiond restore BACKUP_DIR NEW_DIR` はバックアップの受理済み履歴を読み、新しい Node ID、ログ世代、鍵、資格情報で復元する。元のノードディレクトリの直接起動にはこの復旧処理が適用されない。[復元手順](../ops/native-quickstart.md#古いノードバックアップからの復元)
- 実daemonで、有効なノードから再承認を受け、バックアップにだけある更新と既存ノードにだけある更新を双方で取得し、復元先の新規保存も同期できることを確認した。[実プロセス検証](../../design_checks/restore_process.py)

### R24 — 標準解決ツールとローカル管理 Web アプリ

- 属性・kind・本文の候補を版 ID で指定し、固定トークンに含まれる候補と明示した置換対象を照合する。復元では本文と選択した属性・kind を指定する。正確な属性値はノードが固定候補から取得する。
- 共通本文版を取得できるのは所有者の管理トークンで指定した本文候補に限る。曖昧な共通本文版は一覧を返す。SDKが行単位の三者マージ案を生成し、所有者が内容と置換対象を確認して保存する。
- `harmion-admin` は既存SDKでHarmionに接続する独立アプリ。ブラウザは専用のloopback HTTPSで単回リンクを短命なセッションへ交換する。Host・Originとセッションを確認し、外部オリジンと一般アプリからの資格情報なしの操作を拒否する。 [起動方法](../ops/native-quickstart.md#管理-web-アプリ)
- 固定候補の選択、共通本文版の曖昧さ、権限外の拒否をRustテストで確認した。実daemonと管理Webプロセスでは、単回リンク、別オリジンの拒否、マージ案生成時の無更新、明示保存、後着版の保持、正確な数値を含む復元、参加承認、OAuth登録・失効とExportを確認した。一時Firefoxプロファイルでの起動とマージ保存も確認した。 [実プロセス検証](../../design_checks/admin_process.py)

### R25 — 管理 UI の画面構成・Peer とアプリの接続

- 管理 UI を Svelte・TypeScript・Vite に移行し、ダークテーマを標準とした。コンテンツ閲覧と競合編集、概要・Peer・アプリ・Export を分け、同一セッション中の画面移動では編集内容を保持する。保存結果が不明なときは同一 request ID の再試行を画面上部に残す。
- 所有者専用 Metrics API で Content 数・更新数・レコード量・有効登録数を集計する。Peer の Active は参加状態として表示し、到達性については手動同期の結果と時刻を表示する。
- Peer は QR の生成・画像読み取り・カメラ読み取りと接続コードの貼り付けに対応する。QR は960px・4モジュールの余白で生成し、拡大表示と画像保存を用意する。カメラは解像度・連続AF・`facingMode` の順に制約を緩め、利用不可・非セキュアコンテキスト・読み取りループの例外を画面に表示する。登録前に Node ID・Cluster ID・公開鍵を表示し、2分以内の単回確認値を使って承認する。
- アプリは登録・認可を1行のコードから開始する。要求のプレビューに保存済みのアプリ名・callback・要求権限を表示し、ノードの認可画面へ引き継ぐ。grant の変更も JSON 入力からフィルターの選択へ移行した。
- 実プロセス検証で、プレビューだけでは Peer を登録しないこと、確認値の再利用拒否、クラスタ違いの拒否、1行のアプリ要求と実際の権限の一致を確認した。Metrics の一般アプリからの拒否も回帰テストで確認した。
- Firefox の一時プロファイルで、ダークテーマ、コンテンツと競合解決の切替、編集保持、マージ保存、QR画像の読み取りから確認後のPeer登録、1行のアプリ登録・認可要求、モバイル幅の表示を確認した。headless Chrome の合成カメラでも、拡大QRの表示とカメラ読み取りから入力欄への反映を確認した。実カメラでの読み取りやすさは残る。Rustの103テストとSvelteの型・整形チェック、Clippyが通過した。

### R26 — 所有者向け同期状態と保存更新の受領確認

- 2026-11-20。App HTTPS の `sync-status`、型付きRust SDK、CLIの `sync-status [--update UPDATE_ID]` を追加した。全管理権限に限定し、一般アプリへのPeer情報公開や複製台数のポリシーは追加しない。[API契約](../core/app-api.md#所有者向け同期状態更新の受領確認)
- SQLite schema v10で、Peerごとに最後の成功ラウンドで観測した受領位置とepoch・確認時刻、最新の試行失敗を保持する。旧DB移行は観測なしから始め、バックアップを新しい Node ID で復元した先には転記しない。
- 更新IDを自分の受理ログ位置へ照合し、相手が認証済みCursor／ACKでその位置まで永続受領した場合に確認済みとする。未確認は不在の証明ではない。未確認件数は欠番を考慮して実レコード数を数える。受信しただけのPeer状態から送信完了を推測しない。
- 自発同期の最新の失敗は限定codeと時刻で返し、過去の受領確認を消さない。次の成功で失敗表示を消す。外部のエラー文・接続先・本文・資格情報は公開しない。取得自体はネットワーク接続を起こさない。
- 初版は完了した固定highラウンドだけを観測として保存する。途中失敗の一部ACKは新しい成功観測にしないため、確認は保守的。観測保存要求前のキャンセルや未コミットのクラッシュ・保存失敗では以前の観測が残る。保存要求後は呼出し元のキャンセル後もDB workerが保存し得る。現在のオンライン状態、第三者への伝播、将来のバックアップを保証しない。
- 独立レビューで、非同期の同期タスクをキャンセルしても `spawn_blocking` の観測保存が続き、同一Peerの次の試行を古い結果で上書きし得ることを指摘された。観測の保存完了まで所有されたラウンドロックをDB workerに保持させ、呼出し元の生存期間から分離した。
- SQLiteテストで再open、旧schema移行、Contentのみのバックアップ復元、更新追加後の未確認、未知ID、失効・期限切れ・権限縮小、欠番・epoch不一致、rollbackと退役を検証した。ネットワークテストでACK喪失後のCursor再確認、不正Cursor、同期中の退役、失敗後の過去確認保持と再試行、固定high後の受信更新を確認した。[SQLiteテスト](../../crates/store-sqlite/tests/sync_status.rs)・[転送テスト](../../crates/net-native/tests/sync_transport.rs)
- 呼出し元を観測保存中にキャンセルする回帰テストで、成功・失敗の両経路についてロックがDB workerに残り、その後の再試行結果を古い保存が上書きしないことを確認した。[キャンセルの回帰テスト](../../crates/net-native/src/sync/cancellation_tests.rs)
- ワークスペース全Rustテスト、Clippy、fmt、Python意味モデル492順列、record fixtureが通過した。実daemonの2プロセス検証ではHTTPS・irohの両方で未観測・更新単位の受領確認・オフライン保存・失敗後の過去確認保持・クラッシュ再起動後の保持を確認した。既存の5プロセス同期検証も両経路で通過し、実プロセスの新しいNode IDへのバックアップ復元も通過した。

### R27 — 復帰・ネットワーク変化・relay接続時の同期

- 自動同期が有効なdaemonに、復帰・ネットワーク変化・relay接続の監視を追加した。LinuxのOS復帰は安全なrustix APIでkernelのboottimeとmonotonicの差の増加を検知する。実行間隔の長い空白は別の `RuntimeResumed` ヒントとし、時刻変更やプロセス一時停止をkernel suspendと混同しない。
- netwatchのOS由来のアドレス・経路変化と5秒ごとのローカル状態再確認、irohの新しいhome relay接続を再試行の合図にする。初期状態を復帰と断定せず、インターネットや特定Peerの到達性を保証しない。監視の初期化失敗は30秒後に再試行し、周期同期を維持する。
- スケジューラは2秒の整定期間と30秒の再試行波の間隔を設け、ヒントを集約する。backoffを1回だけ迂回し、失敗履歴は維持する。同期中のヒントは次のラウンドに残し、通常の完了時刻で消さない。同時4枠と待機順を維持し、`--sync-seconds 0` は監視も自発同期も起動しない。
- 検知器の模擬clockテストは最初のsuspend、通常の経過、時刻に依存しない判定、欠損・逆行・遅い採取、runtimeの空白を確認する。スケジューラのテストは長いbackoffの迂回、inflight中の保持、連続ヒントの上限制御、待機順を確認する。実relayの停止・同一アドレスへの再起動による通知と監視終了も統合テストする。[監視実装](../../crates/net-native/src/recovery.rs)・[relayテスト](../../crates/net-native/tests/recovery.rs)
- ワークスペースのRustテスト・Clippyが通過した。HTTPS・irohの実daemonで、起動時の失敗により長いbackoffが残った端末を `SIGSTOP/SIGCONT` で一時停止・再開し、120秒の周期を待たずに相手の新しい更新を取得することを確認した。`sync-seconds 0` の端末は再開しても自発同期しないことも確認した。[実プロセス検証](../../design_checks/recovery_process.py)
- 全OSのサスペンド通知、同一構成のまま起きる上流障害の完全な検知、相手の更新通知は追加していない。実kernelのサスペンドやホストの実ネットワーク変更はこの環境では実施していない。実プロセス一時停止はkernel suspendの検証と区別する。

### R28 — 大きな一括取得の符号化と失敗時のtoken増大

- get・conflicts・inspectは、認可後のsnapshotを借用して返すJSON全体のサイズを計測する。属性値・field・候補・版IDを逐次符号化し、上限超過で停止する。候補のvectorやJSON treeを作ってから計測せず、token発行と出力のcloneより前に拒否する。
- 超過時は従来どおり HTTP 413 / `response_too_large`。データや候補を切り捨てて成功にはしない。全管理権限のないアプリにkind候補を公開せず、認可・不存在・削除判定をサイズエラーより先に行う。
- HTTPSの最終応答は、各writeで残り予算を検査するwriterで符号化する。保存結果は従来どおりコミット済みreceiptを返し、viewのみが大きい場合も `saved:true` と元の更新IDを取得できる。
- protocolテストは完全なread/conflict envelope、NバイトとN−1バイトの境界、escape・UTF-8・正確な数値・任意objectキー、kindの可視性、超過時の反復停止を確認する。SQLiteは繰り返した大きな取得の拒否でtoken・basis・receipt・受理ログが増えず、再open後も同じこと、認可判定・tokenのpurposeと固定basis・再利用・保存の再送結果が変わらないことを確認する。[サイズテスト](../../crates/protocol/tests/app_view_sizes.rs)・[SQLiteの大容量取得テスト](../../crates/store-sqlite/tests/large_reads.rs)
- 独立の読取りレビューで認可・wire形式・固定basis・保存receiptへの新しい問題がないことを確認し、全Rustテスト・Clippy・fmt、HTTPS／irohの2・5プロセス同期、意味モデル492順列とrecord fixtureが通過した。
- 全履歴の再projection自体、候補のページ取得、単一の大きな項目のストリーミング、正当な取得で発行されたtokenとreceiptの保持期限は変更していない。R03・R04の残る部分とR10を解消済みとは扱わない。

### R29 — Linuxユーザーサービスと日常運用の手順

- 所有者指定のOS優先順はLinux → Android → Windows。常設レプリカはCloudflare Workersを優先し、Androidは電池・回線制約のある断続接続ノードとする。Interpreterは後回しにする。
- Linux向けに任意のsystemdユーザーサービスtemplateと、release build・所有者限定の配置・明示初期化・ログ・更新・バックアップ・復元の手順を追加した。foreground daemonを `Type=simple` で追跡し、umask・再起動の間隔と回数制限・SIGTERMでの停止を設定する。[unit](../../deploy/systemd/harmion@.service)・[運用手順](../ops/linux-service.md)
- unitはinit・鍵生成・復元・CA設定を自動実行せず、保存済み設定と所有者限定のノードディレクトリを使う。ログアウト後の常駐を保証せず、lingerや実際の導入は所有者の明示操作とする。古いバックアップを同じNode IDで起動するrollbackは手順に含めない。
- 設定のallowlistと、一時的な実行ファイル・targetだけを使う `systemd-analyze --user verify` による静的検証が通過した。ホストへのインストール、サービスの有効化・起動、実systemd lifecycleの検証は行っていない。[静的検証](../../design_checks/linux_service.py)
- Cloudflareの前提確認としてdomain・protocol・nodeの `wasm32-unknown-unknown` 向けcheckが通過した。これはDO保存・同期・認証を実装済みとするものではない。

### R30 — Workers SQLのローカル実ランタイム検証

- NixでNode.js・Pythonを用意し、exact versionとintegrityを固定したnpmのworkerdを使う独立した技術probeを追加した。Harmionの本番Workerや認証の代わりではない。loopbackの空きportと新しい一時保存領域だけを使い、外向きネットワークを許可せず、終了時に全子プロセスを回収する。[再現手順と限界](../../design_checks/worker_sql/README.md)
- 実際のSQLite-backed DOで、正常prefixの後・cursor書込みの後に投げた例外によるrollback、同一ID同一bytesの重複、異なるbytesの拒否、TERM・SIGKILL後のidentityとログ・cursor保持を確認した。killは保存flush後であり、commit途中のクラッシュや電源断を保証しない。
- `transactionSync` のcallbackからError objectを普通にreturnするとcommitすることを確認した。RustのErrは通常値として返さず、Rustframeの後でJS例外へ変換するbindingが必要。Rustのpanic/trapや完全なStore適合性をJS probeの結果だけで保証しない。
- i64両端と2^53を超える値は、文字列parameterからSQL INTEGERへcastし、TEXTとして取得すると正確に往復した。BLOBもbyte一致を確認した。通常のJS Numberでは `9007199254740993` が `9007199254740992` になるため、DO adapterでの数値変換は無条件にNumberを経由させない。
- 別のstandalone Rust/Wasm spikeでは、非`'static`の借用を含むFnOnceを `transactionSync` に渡し、通常のRust Errで元のエラー・cleanupを保ちながらSQLとcursorをrollbackすること、成功時のcommitとu64文字列parameterのbyte一致を実ランタイムで確認した。Harmionの全Transaction portや本番のDO adapterはまだ実装していない。
- 追加したJS shimでは、通常のRust Errだけをtagged resultに戻し、Wasm RuntimeErrorはRustのcatch importへ戻さず外へ伝播する。同じgeneric FnOnce wrapperでのpanicがSQLをrollbackし、直後のRustカウンタが進まず、poison後の全generated functionが呼出し前に拒否されることを実測した。callback成功後・実transaction内のhost例外もrollbackして誤成功を返さない。
- panic対象のexportはJsValue ABIとし、generated JSのfinally/freeによるpoisoned Wasmへの再突入を避け、codegen形も検査する。再開は新しいworkerdプロセスで確認した。実DO isolateの自動破棄・再生成、一般のunwind・OOM・全Store port・実Cloudflareの可用性は未検証であり、production adapter完成とは扱わない。
- 所有者はCloudflare初版を基本的に同期専用とし、将来の遠隔管理を追加できる構造、HTTPS＋ノード署名、所有者による初期鍵・クラスタ情報の導入という方向を確認した。具体的な契約は[Cloudflare設計案](../core/cloudflare.md)で整理し、Tailnet／Accessは参加認証と区別する。

### R31 — 起動時の履歴検査をContent単位にする

- schema v7以降のDBは、全履歴のGraphを同時保持せず、Content・受理位置の順でレコードを逐次decodeし、一つのContentだけのGraphで完全性を検査する。各行の元bytesをまとめたVecや、全Content IDの集合も作らない。元のログは省略・削減しない。[起動時検証](../../crates/store-sqlite/src/startup.rs)
- Content別索引を正本として信頼しない。正本accept_logの全行がちょうど一つの索引行に対応すること、孤立行がないこと、全体のupdate ID／位置が重複しないこと、各レコードのcanonical bytes・digest・ID・Content割当・正の位置・依存関係を検査する。破損は修復・無視せず起動失敗とする。
- schema v6以前は索引構築の移行に全Graphが必要なため従来経路を残す。参加状態の検証や後続migrationは維持し、schema・API・保存の意味は変更しない。
- 複数Contentの交互履歴、欠番、競合、削除、旧schema移行、索引の欠落・孤立・誤割当、ID・位置の重複、bytes・digest不正、別Contentへの不正参照、root衝突等をテストした。実SQLiteのquery planは索引のcovering scanと正本のprimary-key lookupを使い、元bytes全体の一時sortを行わないことを確認した。[起動回帰テスト](../../crates/store-sqlite/tests/startup.rs)
- 独立の読取りレビューで、依存関係・全体のID重複・正本の検証漏れや旧移行の退行がないことを確認した。全Rustテスト・Clippy・fmt、実daemonのバックアップ復元とHTTPS／irohの復帰同期検証も通過した。
- 単一Contentの大きな履歴、参加証明全体の再構築、SQLite自体のメモリ、search projection等の全派生索引の破損検査を解消したとは扱わない。起動時間や総RAMに固定の上限を保証する変更ではない。

### R32 — 実験的な署名HTTPS transport envelope codecのみ

- 署名HTTPS draftのbounded canonical frame、型付きmessage/error、用途別signing bytesとframe hash、canonical HTTPS DNS originの構文検査をprotocolに追加した。標準URL parserを使い、数値hostのIP別表現・userinfo・非HTTPS・非canonical originを拒否する。[codec](../../crates/protocol/src/https_peer.rs)
- 署名は不透明な64 bytes。暗号検証・信頼・freshness・challenge消費・HMC v2・ネットワーク入口を実装したわけではない。現行nativeのcapabilitiesやendpointへ接続せず、Cloudflareレプリカ対応済みとは扱わない。
- 独立Python generatorによる18 fixtureと、7件のfocused testで5種類のframeとresponse-error、元HPQ/HPS bytes、制限・不正入力・identity/class・signing input/hashを確認した。既存record・membership・peer fixtureは維持する。[テスト](../../crates/protocol/tests/https_peer.rs)・[fixture照合](../../design_checks/https_peer_fixture.py)
- 所有者のquota節約指示により、この小単位を区切りとして新たなCloudflareレプリカ・Android・Windows実装には進まない。実装済み／未実装と次回の手順は[引継ぎ文書](handoff-2026-11-20.md)へまとめる。

### R33 — 既知署名identityの永続pin

- 署名HTTPSの本人確認を現在の参加grantから分離した。`(node, signing_key, binding)`をprovenance付きで永続化し、退役・競合・未確認になっても保持する。pinは書き換えず、同じ鍵または同じbindingを別Node IDへ再利用しない。SQLite schema v11で追加し、`peers`のbinding種別に署名HTTPS用の種別2を予約した。[pin実装](../../crates/node/src/identity.rs)・[保存](../../crates/store-sqlite/src/lib.rs)
- 挿入は明示的な所有者操作（approve・join・回復trust）と、受理transaction内で有効だったadmissionだけに限る。`apply`は同じtransactionでActive参加者のpinを挿入し、失敗すれば参加受理ごとrollbackする。受信しただけの履歴やcut外の主張からはpinを作らない。[参加状態](../../crates/node/src/membership_state.rs)
- 旧DB移行は、現に有効なActive参加者の正確な鍵・bindingと、trust root／回復rootだけをseedする。署名鍵が検証できない旧peer行や退役済みの古いpeerはunknownのまま残し、v2の認証には使わない。nativeの既存経路は引き続き動作する。有効なActive参加者にpinが無いDBは起動時にfail closedする。
- 受理時に無効なcut外Admitを退役issuerが作っても、犠牲者のpinと有効な参加状態を変えないことを実SQLiteで確認した。poison鍵は認証に失敗し、pin済み鍵のevidence交換は成功する。未知・target-only・鍵再利用・pin上書き・移行前peerを拒否するテストも追加した。[回帰テスト](../../crates/store-sqlite/tests/identity_pins.rs)

### R34 — HMC v2 SignedHttps bindingと登録形式v4

- HMCにversion 2とtag 2 `SignedHttps([u8;32])`を追加した。bindingの鍵は`Member.signing_key`と一致することをencode/decodeで強制する。v1 TLS DER・irohの元bytesとversion 1のRetire/Dismissはバイト同一のまま。v2のRetire/Dismissは導入せず、bindingを持たない操作はv1で出す。読み手はv1とv2の両方を受け付け、未知version・tag混在・binding鍵不一致・trailing bytesを拒否する。[codec](../../crates/protocol/src/membership.rs)・[回帰テスト](../../crates/protocol/tests/membership_v2.rs)
- binding一意性はtransport種別ではなくbindingの鍵そのもので比較する。退役したcloudノードと別Node ID・別鍵の後継は区別され、同じ鍵の再利用は拒否される。既存のevaluateは同じNode IDの鍵・binding不一致を引き続きIdentityMismatchとして拒否する。
- peer登録JSONはversion 4と`transport: signed_https`（canonical origin）を追加した。v4はmembership signerとトップレベル`signing_key`を必須とし、Ed25519として使えない鍵を登録時に拒否する。v3（native TLS/iroh）とv2（署名なし）の受け入れは維持し、versionとbinding種別の取り違えは拒否する。[登録処理](../../crates/net-native/src/app.rs)・[管理Web](../../apps/admin/src/api.rs)・[経路テスト](../../crates/net-native/tests/signed_https.rs)
- 独立Python generatorのHMC v1/v2 fixture 15件（元bytes・署名入力・ID）とRustの突き合わせを追加した。[fixture生成](../../design_checks/membership_fixture.py)

### R35 — 署名HTTPSのchallenge交換とfreshness検証

- MembershipSignerに、署名HTTPSの5種類のframeだけを署名する型付き操作を追加した。任意のmessageへ署名するoracleは公開しない。検証は呼出し元が既にpinした鍵で行い、frame内の鍵を信頼しない。signing bytesは用途別domain分離済みのcanonical frameで、応答は交換hash・challenge hash・client/server nonce・generationへ結合する。[署名・検証](../../crates/node/src/https_peer.rs)
- `POST /peer/v2/challenge`はchallenge requestの署名検証後にだけ発行し、未知の相手には行を作らない。同じ`(generation, requester, client_nonce)`の同一要求には同一challenge bytesを返し、TTLを延長せず行も増やさない。異なるcommitmentは拒否する。challengeは署名してからhashを保存する。
- `POST /peer/v2/exchange`は、保存済みの全binding・inner digest/length/class・期限・generationを照合し、`unused→used`をCASで消費してからnode handlerへ渡す。同時実行では最大1回だけdispatchする。handlerが失敗・退役・競合でも消費は戻さない。応答は消費した交換へ結合した署名付きHPSまたは限定codeの署名付きエラーで、HTTP statusと一致する。
- 状態は1 MiB以下の行数上限（要求元8件・全体256件）、req/全体のdurable token bucket、challenge TTL 60秒、期限切れ・消費済み・旧generation行の有界回収を持つ。消費済み行は即時回収し、8件上限がコマンド数上限にならないようにした。TTLはreplay hygieneで更新因果には使わない。
- 認証clockは、永続high-waterより戻ったwall clockをfail closedにし、runtimeのmonotonic経過で期限判定だけを前に進める。durable high-waterは観測wall timeの最大値のみ。cold startはgeneration・行・high-waterを保持し、明示的なgeneration resetだけがlive challengeを失効させる。
- SQLite schema v12にtransport状態の表を追加した。再起動・複製要求・競合commitment・消費後再送・期限切れ・generation reset・clock逆行・行数上限・token bucket・退役後のevidence許可とdata拒否を実SQLiteで検証した。[テスト](../../crates/store-sqlite/tests/https_peer_service.rs)

### R36 — 署名HTTPSのPeer入口、native transport、DO adapter境界

- native用のv2入口を追加した。POSTのみ、固定2 path、query・Origin・Host一致・本文上限を検査し、pin解決と署名検証の前にchallenge状態を一切作らない。data classはpinに加えて両者の現在のActive状態を予備確認する（node handlerは自分のtransactionで再確認）。1接続の処理は期限付きで、接続数も制限する。[入口](../../crates/net-native/src/peer_v2.rs)
- native outbound transportは、challengeを検証してからexchangeを送る。TLSは通常のWebPKI（hostname・期限・server-auth）を検証し、追加の所有者提供rootは完全なchain検証のtrust anchorとしてのみ使う。redirectは追わず、200以外・不正な署名・今回のattemptと結び付かない応答を拒否する。適用先originはpeerのbindingと完全一致させる。[transport](../../crates/net-native/src/lib.rs)
- 実TLSのloopbackで、テスト用CAの完全なchain検証、challenge→exchange→HPS応答、未知の要求者拒否、別server鍵拒否を確認した。TLS検証を無効化した経路は存在しない。[実通信テスト](../../crates/net-native/tests/peer_v2_https.rs)
- `harmion-worker` crateを追加し、DOのhost境界（同期transaction・rollback・`sync`）と、その上のdurable challenge store、HTTP型に依存しないPeer入口を実装した。worker crateは`wasm32-unknown-unknown`でcheckが通る。peer-onlyのDO node保存adapterはR38で追加した。Workers配線・bootstrap・secret・TLS終端・実Cloudflare配置は行っていない。[adapter](../../crates/worker/src/lib.rs)・[テスト](../../crates/worker/tests/entry.rs)
- 未検証: 実DO isolateのeviction中のchallenge CAS、実hostのtransactionSync/syncとの接続、実CloudflareのTLS・routing・quota・料金、実ネットワークのredirect/SSRF/プロキシ、Android/Windows、実deploy。ローカルloopbackとmemory hostの成功をCloudflare可用性の保証とは扱わない。

### R38 — DOのpeer-only node保存adapter

- `harmion-worker`に、Durable Objectの同期SQL境界上のpeer-only `Store`を追加した。record logとContent索引、peer cursor、membership log・cursor・root・回復root、peers、署名identity pinを実装し、Peer同期に必要な経路だけを提供する。App API、Query/Subscribe、OAuth、token、request receipt、sync観測は`Storage`エラーでfail closedし、存在しないデータを装わない。
- 64-bitの位置は8-byte big-endian BLOBで保存・比較し、JS Numberを経由しない。`seq`はtransaction内で最大値+1を採番し、hostのImmediate相当のtransactionで直列化する。record bytesは元のまま保持し、読み出し時にseq・update ID・digestを再検査する。
- nodeのtransaction errorはhostのrollback要求として渡し、host transactionが失敗を返した後に元の`Error`型で呼出し元へ戻す。`CursorMismatch`・`PeerRetired`・`IdentityMismatch`等の意味を`Storage`へ潰さない。
- 実SQLiteをhostの代役にしたテストで、challenge→exchangeのmembership/status、Accept→Ack→Page、再open後のlog・cursor・pin保持、別Node IDでのopen拒否、不整合pageのrollback（log/cursor不変）、App/Query面のfail closedを確認した。[adapter](../../crates/worker/src/store.rs)・[テスト](../../crates/worker/tests/worker_store.rs)
- 自己レビューでの限界: workerd/DOのJS SQL bridge（`sql.exec`相当）とWorkerのfetch・routing・TLS終端・bootstrap・secretは未実装。起動時の全履歴検証はDOでは行わず、読み出しごとのrecord検査とSQL制約に依存する（nativeのstartup検証と同等とは扱わない）。search projectionはno-opで、App APIを公開しないpeer-only前提。実DOのeviction・multi-region・課金は未検証。

### R37 — 署名HTTPS実装の自己レビュー

実装後に次の問題を発見し、修正した。

- native server/clientの乱数取得失敗がゼロnonceへfallbackしていた。challenge/交換のnonceが予測可能になるため、失敗をEntropyエラーとして扱い、challenge発行・exchangeを開始しないよう変更した。service層の乱数sourceは`Result`を返し、storage transaction内でも失敗を伝播する。
- `identity::pin`は直接呼出しではSignedHttps binding鍵と署名鍵の一致を強制していなかった。HMC v2のencode/decodeに加えてpin層でも拒否する。
- 旧DBでtrust root／回復rootの自己署名証明書がmembership logに重複していない場合、pin移行がCorruptLogで失敗し得た。rootのdurable状態から同一memberを特定できる場合はowner provenanceでseedするよう修正した（runtimeのpin挿入も同じ）。
- challenge routeの本文上限がexchange用の4 MiB+8 KiBだった。metadata frameの8 KiB上限をroute別に適用した。
- 登録v4の署名鍵をEd25519公開鍵として検証していなかった。使えない点を保存すると将来も認証できないため、登録時に拒否する。
- WebPKIのhostname検証を実通信テストへ追加した。別hostnameのテストCA証明書を提示するserverへの接続は失敗し、検証無効化や`harmion.local`上書きの経路が無いことを確認した。
- 自己レビューで残した制約: 同一challenge要求の完全な重複は行を増やさないがrate bucketも消費しない（接続数・期限・署名検証の上限内）。同時に同一exchangeを投げる並行試験は実threadでは行っていない（CAS文とImmediate transactionで最大1回になる設計）。実302応答の追従拒否は経路として存在しないが実serverでは未試験。worker hostの`sync`は呼出し側の責務で、memory host試験では物理flushを模擬していない。

### R39 — デプロイ時provisioningと読み取り専用Worker管理API

- host専用の`provisioning::provision`を追加した。所有者が渡す自分のMember、自己署名のtrust root、自分のadmission証拠、初期contactを検証してから、membership identity・root・証拠・pinを1つのtransactionで設定する。鍵とNode IDの一致、rootが自己発行anchorであること、全証明書の署名、signed-HTTPS bindingの鍵一致とcanonical origin、contactの重複を検査する。[実装](../../crates/node/src/provisioning.rs)
- 同一manifestの再適用は冪等で成功し、異なるroot・identity・鍵は`IdentityMismatch`、無効な証拠は署名・bindingエラーとして失敗する。まだadmissionが無い場合は、明示pin済みcontactが1つ以上あるときに限りevidence交換のbootstrapとしてUnconfirmedを許す。鍵を暗黙に再生成しない。[回帰テスト](../../crates/store-sqlite/tests/provisioning.rs)
- 同じprovisioningをpeer-onlyの`WorkerStore`上でも実行し、membership状態・root・pinが作成され、provision後に固定pinの相手とchallenge/exchangeできることを確認した。[Workerテスト](../../crates/worker/tests/worker_store.rs)
- 読み取り専用のWorker管理APIを追加した。`capabilities`（mode=worker、read_only、画面・操作ごとの可否）、`provision-status`、`members`、`peers`、`overview`のみを許可し、未知operation・書き込みoperationは404で拒否する。Appデータ・競合・OAuth・Export・sync・Peer承認は「利用不可」として明示し、架空の値を返さない。[実装](../../crates/worker/src/admin.rs)
- 管理画面の認証は、Cloudflare Accessを外層、デプロイ発行Bearerをアプリ層の二重防御とする方針を確定した。`bearer_matches`は定数時間比較で、期待tokenが未設定なら常に拒否する（fail closed）。読み取り専用の初版では、参加承認・退役・syncは無効化する。
- 現時点の未実装: 既存Svelte UIのcapability連動とBearer入力、workerd/DOのJS host bridge、Workerのfetch/static asset/TLS/routing配線、実Cloudflare配置。native adminの既存画面は変更していない。

### R40 — 管理画面UIのcapability対応と読み取り専用表示

- Svelte管理画面を、native管理サーバーとWorker管理APIの両方で使えるように拡張した。起動時に`/capabilities`を取得し、`sections`で画面タブを、`operations`で操作を出し分ける。native管理サーバーは`/capabilities`を提供しないため404となり、従来どおり全画面・書き込み有効のnativeモードとして動作する。[APIクライアント](../../apps/admin/ui/src/lib/api.svelte.ts)
- Workerモードは、`/capabilities`が未認証で401を返すこと（native管理サーバーは404）で検出し、起動リンクではなく管理者トークン入力フォームを表示する。`window.__HARMION_ADMIN_MODE__ = "worker"`があればそれを優先する。トークンは`sessionStorage`に保持し、`Authorization: Bearer`で送る。Cloudflare Accessは外層で、アプリ層のBearerは必須のまま。[App](../../apps/admin/ui/src/App.svelte)
- 読み取り専用モードでは、Contents・Conflicts・Apps・Exportのタブとページを描画せず、Peer画面も承認・参加・退役・手動同期・QR読み取りを出さない。代わりにrouting projection（transport・origin/endpoint・pin provenance・retired）と参加状態を読み取り専用で表示する。[Peer画面](../../apps/admin/ui/src/pages/Peers.svelte)
- OverviewはWorkerの応答形（metrics/permissions/peer_transferがnull、peers配列、provisioning設定状態）を受け入れ、取得できない値を0や「有効」と偽らず「—」「設定済み/未設定」で示す。[Overview](../../apps/admin/ui/src/pages/Overview.svelte)
- 検証: `npm run check`（svelte-check 0 errors）、`npm run format:check`、`npm run build`が成功し、Rustのworkspace buildで埋め込みアセットとして再生成される。native管理画面の起動リンク・セッション・書き込み系の挙動は変更していない。
- 実Cloudflare配置・Accessポリシー・secret配布・TLS終端は行っていない。workerd上の配線はR41で実装した。

### R41 — workerd/DOのJS SQL bridgeとWorker配線

- wasm32専用の`do_bridge`を追加した。JSの`storage.transactionSync`と`storage.sql.exec`を`SqlHost`/`KvHost`として接続し、同一の`transactionSync`境界でchallenge CAS・membership log・record pageを扱う。非`'static`のclosureはwasm-bindgen 0.2.130の`ScopedClosure`でJSへ渡し、Rustの`Err`をrollback用のthrowへ変換した後、元の`Error`型を保持して返す。BLOBは`Uint8Array`、64-bit位置は既存どおり8-byte big-endian BLOBで扱う。[bridge](../../crates/worker/src/do_bridge.rs)
- challenge storeはDOの非同期KVではなく、同じSQL transaction内の`kv`テーブルに置いた。CASとrate bucketが同期transactionで原子になる。[host](../../design_checks/worker_do/host-api.js)
- Worker配線は`/peer/v2/challenge`・`/peer/v2/exchange`、管理API（`/capabilities`等と`/admin/*`）、host専用`/provision`（bootstrap token必須）、静的UIアセットを提供する。各exportの後に`storage.sync()`をawaitしてから応答する。Bearerはアプリ層で検証し、未認証の`/capabilities`は401を返す。[worker](../../design_checks/worker_do/worker.js)・[config](../../design_checks/worker_do/config.capnp)
- 管理画面はWorkers Assetsとして配信され、`run_worker_first`でAPIのみWorkerへ送る。UIは401/404でWorker/nativeを判別し、Workerではトークン入力・読み取り専用表示になる（R40）。[probe](../../design_checks/worker_do/check.py)
- 検証: 実workerd上で、bootstrap token不一致の拒否、未認証adminの401、UIアセット配信、provisioning、署名付きchallenge→exchange（MembershipStatus）、Accept→Ack→Page、workerd再起動後のlog high=1と管理APIを確認した。クライアントはnativeのRust exampleで、実際のPeer v2 frameを署名・検証する。[client](../../crates/worker/examples/probe_client.rs)
- 自己レビューでの限界: ローカルworkerdのみで、Cloudflare Access・実secret配布・TLS終端・実アカウント配置は未検証。bootstrap tokenは固定のテスト値で、本番ではprovision後の無効化・Access・secret rotationが必要。毎リクエストでschema DDLとidentity解析を行うため、実運用ではisolate単位のキャッシュが必要。`globalThis`のhost差し替えは単一スレッド・非再入前提。transactionSyncのcommitを耐久点として扱い、commit途中のクラッシュ・電源断は未試験。実DOのeviction・multi-region・課金・起動時全履歴検証は未検証。管理APIのrate limitはAccess側に依存する。

### R42 — 登録コード、Worker発のoutbound同期、対称性

- Workerの登録コードを追加した。`/registration-code`（Bearer必須）はprovisioning済みseedから公開鍵を導出し、root・canonical originを含む`harmion-peer:v1:z:`コードを返す。Unconfirmedでも承認に必要な情報が揃う。[admin](../../crates/worker/src/admin.rs)
- probeでコードをgzip+base64デコードし、native管理画面と同じJSON形・Node ID・署名鍵・signed-HTTPS originであることを確認した。[client](../../crates/worker/examples/probe_client.rs)
- Worker発のoutbound同期を追加した。`outbound::sync`はnativeと同じ順序（membership evidence → Status/Cursor/Page/Accept）で、membership logとrecord cursorを更新する。store transactionはawaitをまたがない。[実装](../../crates/worker/src/outbound.rs)
- transportは`fetch`ベースの`signed HTTPS`クライアント。httpsのみ（probeの`.internal` service bindingだけ例外）、redirect拒否、15秒timeout、challenge proofと応答bindingの検証、署名鍵不一致・自己peerの拒否を行う。wasmでは`wasm-bindgen-futures`のasync export `outbound_sync`、nativeではテスト用のscripted transportで同じcoreを検証する。[host](../../design_checks/worker_do/host-api.js)
- `/internal/sync`（Bearer必須）からpeerを指定して1ラウンド実行できる。workerd probeでは未認証の401を確認した。scripted transportのRustテストでは、remote pageの取り込み（high/cursor/record一致）とmembershipのpushを確認した。[テスト](../../crates/worker/tests/outbound_sync.rs)
- 対称性: node daemonは既に全peerへ同期を開始し、葉同士も直接同期できる。Workerは到達可能なpeerにだけ開始できる（NAT配下の葉には到達できない）。Workersは必須のハブではない。[同期ループ](../../apps/daemon/src/main.rs)
- 限界: 同期観測のSQL永続化、実Cloudflareのegress・課金・rate limitは未検証。

### R43 — DO alarmによる定期outboundと2サービス実E2E

- `outbound_peers`と`outbound_sync_list`を追加した。ActiveかつretiredでないSignedHttps peerを列挙し、指定peerだけを順に同期する。Durable Objectのalarmが一定間隔で起動し、peerごとの最終試行・連続失敗を`storage`に保存して、成功時は次回間隔まで、失敗時は指数的バックオフ（最大30分）までスキップする。[実装](../../crates/worker/src/outbound.rs)・[スケジューラ](../../design_checks/worker_do/worker.js)
- workerdをhubとleafの2サービス構成にした。leafはhubのservice binding経由でしか到達できず、外向きoutbound専用の葉を模擬する。leafにrecordを投入し、hubのalarmがfetchでoutbound pullし、hubが別peerへ配信できること、直後の再alarmはバックオフで空になること、再起動後もhigh=1を保持することを確認した。[probe](../../design_checks/worker_do/check.py)
- `wasm-bindgen-futures 0.4.80`は通常のcrates.io依存に戻した（サンドボックスの読み取り専用homeのため一時的に広い権限で`cargo fetch`を実行）。
- 限界: バックオフと最終試行はDO KVに保存しておりSQLの同期観測テーブルではない。alarmの最短間隔・同時実行・実Cloudflareの課金は未検証。native daemon↔WorkersのE2Eは未実施。

### R44 — 本番Worker資産、bootstrap無効化、production smoke

- デプロイ可能なWorkerを[deploy/cloudflare](../../deploy/cloudflare/README.md)に追加した。`wrangler.toml`（Durable ObjectのSQLite migration、Assets、`run_worker_first`、vars）、ビルドスクリプト（wasm＋bindings＋管理UIを`src/pkg`・`public`へ）、本番用`worker.js`・`host-api.js`、運用手順を含む。生成されたbindingsの`host-api`を相対importへ書き換え、wranglerとworkerdの両方で解決できるようにした。
- provisioning完了後は`/provision`が`409 already_provisioned`でfail closedするようにした。同一manifestの意図的な再適用だけ`ALLOW_REPROVISION=1`で許可する。probeで2回目のbootstrapが拒否されることを確認した。
- 本番Workerのworkerd smoke testを追加した。モジュール読み込み、UI配信、未認証adminの401、誤bootstrapの401を確認した。[smoke](../../design_checks/worker_do/prod_check.py)
- 運用手順（Accessの2アプリ構成、secret配布、custom domain、検証、rotation、コスト）をREADMEに記載した。Cloudflare AccessはUI/adminをSSOで保護し、`/peer/*`はBypass、`/provision`・`/internal/*`はBearer/bootstrapで保護する想定。
- 限界: `wrangler deploy`、実Accessポリシー、実secret配布、TLS終端、実アカウントでの課金・quotaは未実施。manifest生成CLI、secret自動rotation、DOのtime-travelバックアップは未実装。production smokeはビルド成果物をworkerdで読み込むだけで、実Cloudflareの挙動を保証しない。

### R45 — native daemonのsyncループをsigned-HTTPS TLSで検証

- `NativeTransport`と`sync::sync_once`を使い、2つの独立したSqliteStore（server/client）をprovisioningして、使い捨てCA＋`localhost`証明書のv2サーバーへ実TLSで接続するテストを追加した。clientのrecordがserverへpushされ（uploaded=1、server high=1）、次のラウンドで同じrecordをpullしてcursorが進むことを確認した。membership evidenceの交換も同じtransportで通る。[テスト](../../crates/net-native/tests/sync_signed_https.rs)
- これでdaemon側の同期ループ、membership_sync、replication、SignedHttpsClient、WebPKI（追加trust anchor）が実TLSで組み合わさって動くことを確認した。Worker DO側のpeerはworkerd probeで別途検証済み。
- 限界: このテストの相手はnative v2サーバーであり、workerd DOをTLS終端の背後に置いた単一プロセスのnative↔Workers E2Eは未実施。daemon本体を設定ファイルから起動してのE2E（App/管理APIの初期化を含む）も未実施。

### R46 — native syncからworkerd DOへのTLS越しE2E

- 使い捨てCA＋`localhost`証明書でTLSを終端し、HTTP/1.1をローカルworkerdへ転送するprobe用フォワーダを追加した。native側は`NativeTransport`＋`sync::sync_once`のまま、workerdのPeer v2エンドポイントへ実TLSで接続する。[example](../../crates/net-native/examples/tls_forward_sync.rs)
- workerd側は本番用Worker（`deploy/cloudflare/src`）を動的origin `https://localhost:<port>`で起動し、hubをprovisioningした。nativeがrecordをpushしてDOのhigh=1になり、次のラウンドで同じrecordをpullしてcursorが進むことを確認した。[driver](../../design_checks/worker_do/native_proxy_check.py)
- これでnativeの同期ループ（membership_sync/replication/SignedHttpsClient/WebPKI）とWorkers DOのPeer入口・SQL保存が、単一プロセスで実際に組み合わさって動くことを確認した。
- 限界: フォワーダはprobe用でデプロイ対象ではない。実CloudflareのTLS・Access・secret配下ではない。daemonバイナリを設定から起動するE2E（App/管理API・管理画面の初期化を含む）は未実施。AlarmによるWorkers発のpullは別probe（R43）で検証済み。

### R47 — ハブ経由のmembership中継と複数peer検証

- workerd probeにmembership中継を追加した。rootが新しいadmissionをhubへ`MembershipAccept`で送り、hubが自身のlogへ追記し、別peerが`MembershipPage`でそのcertificateを取得できることを確認した。[probe](../../design_checks/worker_do/check.py)
- 同じprobeで、root・hub・leafの3ノードのper-peer cursor、leaf→hub→rootのrecord中継、hub発のoutbound pull、alarmバックオフ、再起動保持をまとめて検証している。
- 限界: probeのpeerはnativeのRustクライアントで、daemonバイナリのApp/管理API初期化は通していない。実CloudflareのAccess/TLS配下ではない。hubのlogに追記されたmembershipの重複・長期的な肥大化は未評価。

### R48 — daemonのsigned-HTTPS追加trust anchor

- `harmiond run --signed-https-root <PATH>`（繰り返し可能）を追加し、DER証明書を追加のWebPKI trust anchorとして`NativeTransport`へ渡すようにした。空・過大・読めないファイルは起動前に拒否する。CLIのパーステストを追加した。
- これはprivate CA配下のreplicaにnativeノードから接続するための運用機能で、通常のCloudflare公開証明書では不要。
- 限界: daemonバイナリを実際に起動してpeer承認・同期まで通すE2Eは未実施（同期コアはR45/R46で検証済み）。

### R49 — Worker向けprovisioning manifestの生成と実daemon E2E

- `harmion_node::provisioning::export_manifest` と App API `provision-manifest`、CLI `harmion provision-manifest <JSON|code> [--out PATH]` を追加した。承認済みでActiveなSignedHttps Peerについて、root anchor、root-firstのAdmit証明書列、Activeなcontactsを返す。未承認・identity不一致・権限不足では発行しない。
- 実バイナリE2E [worker_daemon.py](../../design_checks/worker_daemon.py) を追加した。実`harmiond`のfounder Aを起動し、Workerの登録コードをAで承認、manifestを生成してworkerdの`/provision`へ投入、Aからrecordをpush、別の実`harmiond` BがAから参加・pull、AがBのadmissionをWorkerへ伝播した後、BがWorkerだけから新規recordをpullする。A/B再起動後の同期と、2回目の`/provision`拒否も確認する。
- 限界: ローカルworkerdとloopback TLSで、実CloudflareのAccess/TLS/課金は未検証。E2Eはworkerd自体の再起動を含まない（DOの保存耐久はR41のprobeで別途確認）。Workerの`/provision`はhost専用のまま。連続した手動syncはprovisionalなchallenge/rate上限（burst 16、2/s）に達し得る。その場合App APIは429 `peer_capacity`を返し、E2Eは6秒待って再試行する。定期syncはバックオフで再試行する。

### R50 — edit tokenとrequest receiptの30日保持

- schema v13で`edit_tokens.created_at`と`request_results.created_at`を追加した。新規行はホスト時刻を保存し、30日より古い行をGCで回収する。receiptを先に削除し、basis、未参照のtokenの順で消す。方針導入前の`created_at=0`行は削除しない。
- 回収済み・不明なtokenでの保存は`TokenExpired`（HTTP 410 `token_expired`）にした。liveなreceiptが参照するtokenは保持し、同じrequest_idの再送は元の結果を返す。receipt回収後の再送は新しい更新になり得る。
- daemonは起動時と6時間ごとにGCする。テストは回収、live receiptの保持、方針前行の保持、回収後の再取得要求を確認する。
- 限界: 30日は所有者が選んだ下限方針で、tokenが実際に消えるのは次のGC。GCはログのみで管理APIの指標には出さない。旧行は回収しない。長期的なDBサイズ上限を保証するものではない。

### R51 — nativeのv2入口・大容量・鍵変更の扱い

- nativeはiroh/HTTPSのまま公開SignedHttpsピアにしない。WorkerのoutboundはSignedHttps以外をスキップするため現行の端末起点同期は成立する。`peer_v2::serve`は実装済みだがdaemonには配線せず、nativeへv4 SignedHttps登録を使ってadmitすると同期だけ失敗する点を運用上の注意として残す。単一`Member.binding`のためSignedHttpsとirohの併用はできない。公開Linuxピアが必要になった時点で実装する。
- 単一Contentは保存要求1 MiB、応答8 MiBを上限とし、stream/page取得はv1で提供しない。上限超過は413で失敗し、部分的な成功にしない。
- v1は署名鍵ローテーションを提供しない。既知identity pinは同一ノードの鍵変更を拒否するため、端末交換は新しいNode IDでの復元（R23）を使う。遠隔管理grantも提供しない（Peer資格を管理grantへ昇格しない）。これらは欠陥ではなくv1の対象外として明示する。


### R52 — Interpreter v1のローカル初期スライス

- 契約を[interpreter-v1.md](../../contracts/interpreter-v1.md)に確定した。Provider登録（名前、契約v1、JSON objectの入出力スキーマ、kindsだけの任意デフォルトQuery）、`provide`/`call`の独立grant、`manage_apps`による承認、同名承認の一意性と明示置換、呼び出しのtimeout・cancel・エラーを定めた。
- `protocol::interpreter`に登録・呼び出し・Provider入出力・JSON-RPCの型と検証を追加した。Contentは通常値だけを送り、編集トークン・basis・履歴・候補を含めない。大きさは入力Content 64件、呼び出し2 MiB、data 1 MiB、display 64 KiB、details 256 KiB、timeout 100〜30,000 ms。`protocol::websocket`にRFC 6455の限定framing（mask必須、textのみ、2 MiB上限、close/ping/pong）を追加した。[実装](../../crates/protocol/src/interpreter.rs)
- nodeに`interpreter::{registry,provider_session,invocation}`を追加した。registryはSQLite schema v14の`interpreters`と`apps.call`/`apps.provide`を使い、承認・置換・一覧・attach認可を同期transaction内で行う。invocationは編集トークンが固定したスナップショットを生成し、現在のRead権限を再検査する。実行時のセッション・deadline・キャンセル・呼び出し数上限はhost所有の状態機械とした。[registry](../../crates/node/src/interpreter/registry.rs)・[invocation](../../crates/node/src/interpreter/invocation.rs)
- net-nativeにProvider WebSocketの入口（`/provider/v1/connect`）、JSON-RPC attach/invoke/cancel、timeout・キャンセル・切断・置換・grant変更時の終了処理を追加した。HTTPサーバーはhyperのupgradeを有効化し、App APIの`interpreter-*`操作へ接続した。Provider未接続503、timeout 504、cancel 409、入力過大413、応答不正502。[service](../../crates/net-native/src/interpreter/service.rs)
- Rust SDKにApp用`interpreter_*`とProvider用`ProviderClient`を追加し、CLIに6操作、管理UIに一覧・定義表示・承認画面を追加した。既存のgrant編集画面に`call`/`provide`を追加した。
- 検証: protocolのwire検証、node/SQLiteの登録・承認・名前競合・スナップショット固定・Read検査・再起動・Provider失効、invocation/sessionの状態機械、実TLSのProvider接続（attach拒否、二重attach、所有元不一致、成功call、Providerエラー、timeout+cancel通知、明示cancel、切断、grant失効）を確認した。Provider SDKのattach・invoke・timeout cancelも実TLSで確認した。
- 限界: nativeのみで、Worker/DOはInterpreterを提供しない（App APIはfail closed）。遠隔Interpreter・自動起動・サンドボックス・ストリーミング・入力Contentのページ取得・request receipt・Providerごとのgrant/quota/監査・管理UIからのcall実行はv1の対象外。Provider SDKは単一接続のAPIで、自動再接続ループや常駐管理はアプリ側の責務。WebSocketのidle heartbeatは送らない。AndroidのProvider常駐・実行方式は未検証。

### R53 — 統合OAuth接続とInterpreter権限の接続

- 初回接続を「アプリ開始 → 管理UI承認 → アプリのポーリング完了」に統合した。アプリは`connect-start`でアプリ名、loopback callback、任意の`web_origin`、PKCE challenge、state、grant、任意のProvider manifestを送る。所有者は管理UIの「接続」画面で承認・拒否し、アプリは`connect-status`・`connect-complete`でaccess token・refresh token・Provider ticketを受け取る。Provider登録・OAuthクライアント作成・grant確定は承認時の1つのDB transactionで行う。[契約](../../contracts/interpreter-v1.md#6-統合接続)・[node](../../crates/node/src/connect.rs)・[HTTP adapter](../../crates/net-native/src/connect.rs)
- OAuth grantに`call`と`provide:BASE64URL` / `provide:all`を追加した。`provide_names`を列挙したアプリが同じ名前のProviderを登録すると、所有者の追加承認なしでapprovedになる。grant変更・失効で許可されなくなった登録は同一transactionでsupersededになる。`call`/`provide`はRead/Writeを含意しない。[access](../../crates/node/src/access.rs)・[OAuth](../../crates/node/src/oauth.rs)
- SQLite schema v15で`app_provide_names`、v16で`connection_requests`を追加した。接続要求は5分・同時32件、secretはverifierだけを保存し、完了はPKCE S256と単回secretで認可する。完了応答を失った場合は要求を作り直す。[store](../../crates/store-sqlite/src/lib.rs)
- Webアプリ向けにOAuth専用originの`/connect/start`・`/connect/status`・`/connect/complete`と`/connect`ヘルパーページを追加した。ヘルパーは承認・拒否・期限切れを`window.opener.postMessage`で通知し、secretやトークンは渡さない。CORSはloopback originだけに許可する。開始応答はOAuth originが有効なら`verification_url`を返す。[browser adapter](../../crates/net-native/src/oauth_browser.rs)
- ブラウザProvider用に30秒・単回のticketと`wss://.../provider/connect?ticket=...`を追加した。ticketはアプリとprovider IDを束縛し、接続時に現在のgrant・承認状態をDBで再検査する。Provider WebSocketはOAuth originでもupgradeを有効にした。[service](../../crates/net-native/src/interpreter/service.rs)
- Rust SDKに`connect_*`と`interpreter_ticket`、CLIに`connect-list`・`connect-approve`（`--deny`/`--replace`）、管理UIに「接続」画面を追加した。`connection.json`に任意の`oauth_origin`を追加した。
- 検証: protocolの接続要求検証、node/SQLiteの開始・承認・拒否・期限切れ・完了・単回性・名前付きProvideの自動承認・grant変更時のsuperseded・Provider置換、実TLSのApp API統合接続E2E（Provider attachからcallまで）、OAuth originのticket WebSocket E2E、OAuth scopeのround-tripを追加した。`cargo test --workspace --offline`、Clippy `-D warnings`、fmt、管理UIのcheck/buildが成功した。
- 限界: 所有者認証は引き続き`admin.secret`と管理UIセッションで、クラスタ所有者・OS鍵保管・Passkeyは未実装（[メモ](../core/owner-auth-memo.md)）。完了応答の再送はできず、Webアプリのポップアップ自動化・QR・アプリ側の接続UIは提供しない。Provider名の縮小で既存Providerセッションを即座に閉じるのは、`provide`全体の削除時だけ。Worker/DOはInterpreterと統合接続を提供しない。ticketはプロセス内メモリだけに保持し、ノード再起動で失効する。

### R54 — 統合接続の権限再評価とWeb ticket再発行

- 統合接続の`connect-approve`とOAuthの`/oauth/decision`でも、grant変更後に`SharedStore::notify_app_changed`を呼ぶようにした。`disallowed_providers`が現在の`provide_names`で許可されない登録を返し、`Service::app_changed`が該当Providerセッションを閉じ、実行中invocationを503/401で終了する。`provide_names`の縮小でもセッションを閉じる。[registry](../../crates/node/src/interpreter/registry.rs)・[service](../../crates/net-native/src/interpreter/service.rs)
- 手動の`interpreter-register`は`provide_names`外の名前を403で拒否し、手動`interpreter-approve`も登録元アプリの現在grant・有効期限を再検査する。approvedだがattachできない名前付きProviderを残さない。
- OAuth originに`POST /connect/ticket`を追加した。`Authorization: Bearer <access token>`と`{"provider_id":"hex"}`で、`connect-complete`後にticketを失っても再発行できる。CORSは`Authorization`を許可し、ticketはアプリごと8件・全体128件に制限した。[oauth_browser](../../crates/net-native/src/oauth_browser.rs)
- 検証: 統合接続の再承認で接続済みProviderがcloseされるE2E、サービス単体の名前縮小close、手動register/approveの名前上限、ticketの単回・期限・アプリ単位容量、OAuth originのticket再発行CORSを追加した。全workspaceテスト、Clippy、fmt、wasm check、管理UI check/build、設計チェックが成功した。
- 限界: ticketは引き続きメモリ保持で、ノード再起動時はaccess tokenから再発行が必要。`connect-complete`自体は単回のままで、トークン応答を失った場合は要求の作り直しが必要。grant変更とセッション通知の間には短い非transaction区間があり、同時grant変更では古い許可名で閉じる可能性がある。

### R55 — 実プロセス接続E2EとProvider運用hardening

- 実`harmiond`＋`harmion-admin`を起動する統合接続E2E [connect_process.py](../../design_checks/connect_process.py) を追加した。`connection.json`の`oauth_origin`、OAuth originの`/connect/start`・CORS、管理UI APIの`/connect-list`・`/connect-approve`、`/connect/status`・`/connect/complete`、Provider ticketの再発行、pinned App APIのaccess token、OAuth originのticket WebSocket attach、ヘルパーページを確認する。
- Provider WebSocketに20秒間隔のPingを追加した。書込み失敗でセッションを閉じる。Pongの期限監視はv1では行わない。
- Rust SDKの`ProviderClient`に`reconnect`、`reconnect_with_retry`、`connect_with_retry`を追加した。transport/timeout/429/503だけを指数backoffで再試行し、attach拒否は即時失敗する。E2Eで同一Providerの新しい接続による旧セッションcloseと、その後のreconnectを確認した。
- `connect-complete`の成功応答を60秒間プロセス内キャッシュし、同じsecret・PKCE verifierの再送に同じトークン応答を返すようにした。ノード再起動後はキャッシュされない。
- Interpreterの同時実行上限にProviderごと8件を追加した。ノード全体32件・アプリごと8件と独立して検査する。
- 検証: 全workspaceテスト、Clippy、fmt、wasm check、管理UI check/build、`connect_process.py`、既存の設計チェックが成功した。
- 限界: 完了キャッシュはメモリのみで、生のaccess/refresh tokenを最大60秒保持する。Pongの期限監視・自動invocation再送・永続auditは未実装。Providerごとのquotaはプロセス内の同時実行上限だけで、永続的な課金・監査はない。`connect-complete`のキャッシュはプロセスごとなので、複数プロセス配置では同じ応答を保証しない。

### R56 — 所有者承認の端末確認とノード検証SSH assertion

- 管理操作をR0/R1/R2に分類し、R2（grant変更、参加・退役、接続・Provider承認、Export、OAuth認可、所有者credential管理）は起動端末での単回承認を必須にした。`harmion-admin run --approval=terminal|stdio|deny`、既定はterminalで、非TTYではR2を拒否する。管理セッションはアイドル10分・絶対30分にした。[approval](../../apps/admin/src/approval.rs)
- ノードは`owner-challenge`で単回challengeを発行し、R2要求の`X-Harmion-Owner-Challenge`と`X-Harmion-Owner-Signature`を検証する。statementはcluster/node/operation/target/args hash/session/challenge/期限を固定幅で結合し、SSHSIGのnamespaceは`harmion-owner`。検証はノード上の`ssh-keygen -Y verify`で行い、Rustの秘密鍵管理やagent接続をノードへ持ち込まない。`enforce=1`では`admin.secret`だけではR2を実行できない。[owner](../../crates/node/src/owner.rs)・[protocol](../../crates/protocol/src/owner.rs)
- 最初の所有者鍵はdaemon停止中の`harmiond owner-enroll --ssh-key PATH`で登録する。オンラインの追加enroll・revoke・enforceは既存assertionを必要とし、recoverはオフライン回復コードと新しい鍵で全credentialを置き換える。監査は`owner_audit`へhash chainで記録する。schemaはv17。
- Rust SDKへ`OwnerSigner`/`SshSigner`、`owner-challenge`、`call_owner`、`export_directory_signed`を追加した。CLIは`owner-status`・`owner-enroll`・`owner-revoke`・`owner-recover`・`owner-enforce`と、既存R2コマンドの署名付き実行を提供する。管理サーバーも署名付きR2を送る。[client](../../crates/client/src/lib.rs)・[cli](../../apps/cli/src/main.rs)
- 検証: `nix develop`のdev shellで`cargo test --workspace --offline`、`cargo clippy --workspace --all-targets --offline -- -D warnings`、`cargo fmt --all -- --check`、管理UIの`npm run check`/`npm run build`が成功。`owner_https`テストで、assertionなしのR2が403、正しい鍵のenrollが成功、未登録鍵が403になることを確認した。実プロセスで`harmiond init`→`owner-enroll`→`run`→`owner-status`、PTY上のCLI `owner-enroll`（端末承認→SSHSIG→ノード検証→credential追加）、および実`harmion-admin run --approval=stdio --owner-key ...`から`/export`を呼び、端末承認とSSHSIG検証を通ってExportが成功することを確認した。設計チェック`admin_process.py`、`connect_process.py`、`oauth_process.py`、`export_process.py`、`two_process_sync.py`（HTTPS/iroh）、`membership_process_sync.py`（HTTPS/iroh）、`recovery_process.py`、`restore_process.py`が成功した。
- 限界: 同一OSユーザーの任意コード実行は依然として保証外。`ssh-keygen`が無いホストではR2をfail closedする。管理UIに所有者credential管理画面はなく、追加・失効・回復はCLIのみ。`admin.secret`の二段階ローテーションは未実装。WebAuthn/Passkey、OS鍵保管、Cluster Owner、thresholdは未実装。

## 基準時点の複数ノード同期の検証条件

1. 3〜5ノードで、A↔B↔Cの中継、循環、分断中の別々の編集、後着の競合解決、再送が収束し、静止後のログ件数が増えない。
2. 1台の参加承認が他の信頼済みノードへ伝わる。別クラスタ・偽署名・Node IDへの鍵差替えを拒否する。
3. 退役が伝播し、再送で復活しない。退役元が承認した別ノードの参加資格を連鎖失効しない。
4. 管理情報の途中失敗・再起動・重複と受信順序を確認する。管理情報を正本ではなくキャッシュとして扱って消さない。
5. 1台が到達不能でも他のオンライン端末が同期を進める。実daemon・CLIで確認する。
6. 全体の既存テスト、fmt、Clippy、fixture整合性を通す。追加機能だけの狭いテストで全仕様準拠を主張しない。


## 基準時点の実行記録

- `cargo test --workspace --offline`: 成功。JSON属性の変形と、停止したPeerによる他Peerの待機に回帰テストを追加。
- `cargo clippy --workspace --all-targets --offline -- -D warnings`、`cargo fmt --all -- --check`: 成功。
- `design_checks/multi_process_sync.py`と`--iroh`: 最終版でも両方成功。5つのdaemonと実DBを使用。隣接ノードのapprove/joinから参加証明が行き渡るchain/ring、分断中の並行編集、解決後の後着編集、クラッシュ再起動、有限の再送、1台停止中の周期同期と復帰を確認。
- `membership_process_sync.py`と`--iroh`: 両方成功。4ノードで一度の参加承認の転送・退役伝播・確認済み子の維持・自己退役・相互退役・第三ノードからの確定／却下・クラッシュ後の状態保持を検証。
- 同スクリプトで、2ノードの相互退役から新しい回復ノードを所有者が明示確認して復旧する経路も成功。ローカルな回復trustを転送しただけでは相手が信用しないことを確認。
- 同スクリプトの別シナリオで、C→Bの退役証明を知らずにAがCを退役させてもBを自動復活させず、保留・停止から明示的な確定で退役できることを確認。
- Rustでは全78テストが通過。署名改変・別cluster・鍵置換・自己署名循環・受信順序・退役cutの固定・再承認・保留対象の自己解除拒否・証明ページの正常prefixのrollback・独立cursor・重複・再open・署名破損・ローカル鍵をクラスタ権限にしないことを含む。

### R57 — 配備前レビューで見つかった認可・Worker・バックアップの修正

- `owner::authorize` は enforcement 無効時でも administrator credential の認証を必須にした。任意の bearer で owner 操作が通る経路を塞ぎ、回帰テストを追加した。
- Worker は経路別 body 上限（challenge 8 KiB、exchange 4 MiB+16 KiB、provision 1 MiB）、Content-Length 事前拒否、`/provision` の body 読み込み前 token 検査、`ALLOW_PROVISION` ゲート、DO ハンドラの直列化、alarm の host 設定を追加した。`/ready` は設定・provision・identity fingerprint（CLUSTER|NODE_ID|EPOCH|SEED|ORIGIN）を検査し、`/state` は liveness のみとした。DO 名は `node:<NODE_ID>` とし、NODE_ID 変更時の rotation を可能にした。
- native の管理 UI は `/capabilities` を認証前に 404 にして Worker との誤判定を解消し、Access Cookie 用に `credentials: same-origin` へ変更した。
- `harmiond reset-peer-v2` は `https_state.high_water` と rate bucket を消去して時計巻き戻しから復旧できるようにした。`harmiond snapshot` はオンライン DB snapshot、snapshot marker、live dir の restore 拒否、`harmiond restore` の backup 不変を実装した。
- オフサイトバックアップとして GPG AES-256 + Workers KV の script と daily user timer を追加した。node directory は1引数で受け取り、一時ディレクトリ以外を削除しない。
- membership log は 16,384 件、request receipt は合計 64 MiB で上限化した。receipt の前倒し回収から処理中の request は除外し、契約を docs に明記した。自動同期は DB エラー時に daemon を停止せず指数 backoff する。
- 検証: `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all -- --check`、`npm run check`、`design_checks/linux_service.py`、`design_checks/worker_do/prod_check.py`（413/ready 503/401/403）、`design_checks/worker_daemon.py`（実daemonのprovision・push/pull・再起動・409・ready 200）、snapshot→restore の実機確認が成功した。
- 既知の上限: membership 16,384 証明書、receipt 64 MiB、管理 UI CA 365日、Cloudflare の Access/WAF と rate limit は運用側で設定する。Cloudflare は native 正本のミラーであり、単独 DR と Worker→native scheduled push は対象外。

### R58 — 実デプロイとオフサイトバックアップの復元演習

- native: `harmiond`/`harmion`/`harmion-admin` を `~/.local/bin`、`harmion@main.service` を `~/.config/systemd/user` に配置し、`systemctl --user enable --now harmion@main.service` と `loginctl enable-linger` を実施した。service は active/enabled、node identity と `owner-status` は enforce=true・audit_valid=true。
- Cloudflare: `https://hub.satler.dev` に `harmion-hub` を配備し、native founder の承認、`provision-manifest`、`POST /provision` を実行した。`/state` 200、`/ready` 200、`/admin/overview` bearer 200、`/provision` は `ALLOW_PROVISION=0` と BOOTSTRAP_TOKEN 削除により 401。native から record を 1 件 push し、Worker の `remote_high=1`・`acknowledged_through=1` を確認した。
- `SYNC_INTERVAL_MS=0` のため同期は native 起点。Peer v2 の deadline を 45 秒へ広げ、Durable Object の初回 cold start で timeout にならないようにした。
- backup: 日次 timer を enabled にし、GPG AES-256 の snapshot を Workers KV (`main/20261122T040821Z.tar.gpg`) へアップロードした。KV から取得→GPG 復号→tar 展開→`harmiond restore`→新 Node ID で起動→`identity` まで復元演習を実施し、成功した。OAuth access token は script が refresh_token で更新する。
- 既知の運用制約: Cloudflare Access/WAF と admin rate limit は未適用。管理 UI の OAuth CA は未設定。Cloudflare は native 正本のミラーで、Worker→native scheduled push は行わない。

### R59 — Cloudflare Access と管理 UI の既定パス

- `hub.satler.dev` に Cloudflare Access を適用した。One-time PIN IdP、`mitsclatw24@mbr.nifty.com` の allow ポリシー、8時間セッション。
- `/peer`、`/state`、`/ready`、`/provision`、`/internal` は bypass。native の Peer v2 同期と監視は Access Cookie を持たないため。
- 実測: `/state` 200、`/ready` 200、`/peer/v2/challenge` 400（bypass 後に Worker の検証へ到達）、`/` と `/admin/overview` は 302 で Access ログインへ。native の Worker 同期は成功。
- `/admin/*` は Access セッションに加えて bearer も必要。curl の自動化には Access Service Token が必要。
- native 管理 UI の状態ディレクトリを `~/.local/share/harmion/admin-ui` へ移し、`provision`/`root`/`run` の `--ui-dir` を省略可能にした。R2 の所有者鍵は `--owner-key`、`HARMION_OWNER_SSH_KEY`、ssh-agent（`ssh-add -L`）の順で自動検出する。
- ssh-agent 経由の `harmion export` が SSHSIG 検証まで成功することを確認した。1Password SSH agent はデスクトップアプリの機能で、CLI 単体では利用できない（`op-ssh-sign` も agent の代替ではない）。

### R60 — native ノード名の解決

- `harmion` / `harmion-admin` のノード指定で、既存 directory になければ `~/.local/share/harmion/<name>` を参照するようにした。`HARMION_NODE_ROOT` で root を変更できる。
- `harmion node list` は `node.json` を持つ directory だけを名前で列挙する。`harmion` の `--node` 省略時は `main`。`harmion-admin run main` も動く。
- `harmion-admin` の状態 directory は従来どおり `~/.local/share/harmion/admin-ui`。ノード名とは独立。

### R61 — OAuth 既定有効化と管理 UI の tracing

- 新規ノードは `init` 時に OAuth の TLS identity を生成し、`oauth_listen` を `127.0.0.1:0` で有効化する。初回起動後の実ポートは `node.json` に保存する。
- `oauth-provision` は既存 CA を再生成せず PEM を返す。更新は `--replace`。`oauth-root` で再取得できる。`--oauth-listen off` で停止できる。
- デプロイ済みの `main` は `https://127.0.0.1:8788`、CA は `~/harmion-oauth-root.pem`。管理 UI の CA `~/harmion-admin-root.pem` とは別。
- `harmion-admin` に `tracing` + `tracing-subscriber` を追加し、stderr / `RUST_LOG`（既定 `harmion_admin=info`）で出力する。stdout は起動URLのJSONのみ。起動、所有者強制/署名鍵、launch link発行、セッション確立・終了、接続上限、認証/Origin拒否、ボディ上限、R2承認の承認/拒否/タイムアウト、transfer上限を記録する。トークン、launch URL、署名、秘密鍵、本文、承認summaryはログに出さない。
- `design_checks/oauth_process.py` と `admin_process.py` が成功。`harmion-admin` の tracing 有効化後も stdout のJSON契約を確認した。

### R62 — 2台目 native の参加・同期・退役

- 本番クラスタに2台目 node `f78c6f25…` を追加した。`init --cluster`、`owner-enroll`、main から `approve`、2台目から `join` を実行し、main/2台目/Worker の3 member が active になった。
- main で `multi node test` を作成し、2台目の `get` で本文を取得できた。2台目から Worker への同期も確認した。
- main から2台目を `retire` し、main の `members` で `state=retired`、pending retirement なしを確認した。main → Worker の同期は `remote_high=2`、失敗なし。
- 退役後、2台目の daemon を停止し、`~/.local/share/harmion/second` を削除した。`harmion node list` は `main` だけになった。main の membership には退役履歴が retired として残る。
- 所有者署名は1Password SSH agent（`SSH_AUTH_SOCK=~/.1password/agent.sock`）で実行した。`ssh-agent` がロックされていても通常のR1コマンドが固まらないよう、agent 検出は2秒で打ち切り、R2実行時だけ遅延検出するようにした。
- Worker の `/admin/members` は Access 有効化後、一時 Service Token では `401` になり直接再取得できなかった。Worker 側の反映は main→Worker 同期の成功（remote_high=2）まで確認し、Access 経由の画面確認は未実施。

### R63 — OpenSSH IdentityAgent の尊重

- `~/.ssh/config` の `IdentityAgent ~/.1password/agent.sock` を `ssh -G` で解決し、`ssh-add -L` と `ssh-keygen -Y sign` の両方に `SSH_AUTH_SOCK` として渡すようにした。`HARMION_SSH_AUTH_SOCK` で明示上書きもできる。
- 既定の `SSH_AUTH_SOCK` がロックされた gpg-agent を向いていても、IdentityAgent が有効なら R2 署名が通る。`harmion export` を `SSH_AUTH_SOCK` 上書きなしで実行し、1Password 経由で成功することを確認した。
- agent の列挙は2秒で打ち切り、R1 コマンドでは agent を触らない。R2 実行時だけ遅延検出する。

### R64 — 独立セキュリティレビューで見つかった復元・バックアップ・承認表示の修正

確認日: 2026-11-22。基準は `f8496b6`。コード読解による独立レビュー（認可、プロトコル/暗号、ネットワーク境界、保存/デプロイ、管理UI）で見つかった指摘のうち、コードで直せるものを修正した。

- 復元の所有者境界: `restore_backup` は Content 履歴だけをコピーし、owner credential・policy・監査・membership を引き継がない。復元先を `owner_policy.enforce=true`・credential なしで起動し、R2 を fail closed にした。所有者は daemon 停止中の `harmiond owner-enroll` で鍵を再登録してから再開する。[復元](../../crates/store-sqlite/src/lib.rs)・[owner](../../crates/node/src/owner.rs)・[手順](../ops/linux-service.md#暗号化したオフサイトバックアップ)・[クイックスタート](../ops/native-quickstart.md#古いノードバックアップからの復元)
- バックアップ: 保持世代の削除（`HARMION_BACKUP_KEEP`、既定14）、暗号化後サイズの 25 MiB 検査、`curl` の接続/全体 timeout と再試行、`TimeoutStartSec`、node 名 prefix、`mktemp` 直後の trap、credential の mode 検査を追加した。Cloudflare の bearer/refresh token は argv ではなく stdin/`--config -` で渡す。KV 専用 API token を 1Password CLI（`HARMION_CF_TOKEN_OP_REF`）または 0600 ファイル（`HARMION_CF_TOKEN`）から取得し、OAuth refresh token を wrangler と共有するとローテーション／再利用検知で家族ごと失効する問題を回避する。`op` は 30 秒で打ち切り、失敗時は token ファイルへフォールバックする。デスクトップアプリ連携は systemd oneshot からは接続できず（reset／unlock 待ち）、無人実行は item だけ読める service account token（`HARMION_OP_SERVICE_ACCOUNT_TOKEN`）か 0600 の `HARMION_CF_TOKEN` ファイルを使う。DB は `VACUUM INTO` で一貫するが、鍵・設定は後続コピーであり同時点ではないことを文書化した。[script](../../deploy/backup/harmion-backup.sh)・[unit](../../deploy/systemd/harmion-backup@.service)・[手順](../ops/linux-service.md#暗号化したオフサイトバックアップ)
- Worker 配信 UI: Workers Assets は `_headers` を無視するため、Worker が `/`・`/index.html` の document を Assets binding から取得して返し、CSP・`frame-ancestors 'none'`・`nosniff`・`Referrer-Policy`・`Permissions-Policy` を付与する。ネイティブ管理サーバーと同じ CSP に揃えた。[worker](../../deploy/cloudflare/src/worker.js)・[config](../../deploy/cloudflare/wrangler.toml)
- 端末承認の表示: `connect-approve` は接続IDだけでなく、app 名・redirect・web_origin・既存 client・要求 grant を端末プロンプトに出す。`connect-start` はプロセス内で 60 回/分に制限した。`/export` の出力先など自由文字列は端末プロンプトで1行に潰す。[admin API](../../apps/admin/src/api.rs)・[server](../../apps/admin/src/server.rs)・[connect](../../crates/net-native/src/connect.rs)
- Interpreter 承認: 承認済み Provider の manifest（schema・default_query）が変わったら `pending` に戻し、再承認を要求する。Superseded から pending へ戻すときも DB の status を更新する。[registry](../../crates/node/src/interpreter/registry.rs)
- 統合接続ヘルパー: 二重 `let encoded` による JavaScript SyntaxError を修正し、fragment の secret 消去と `postMessage` が動くようにした。Provider ticket は WebSocket upgrade 検証後に消費する。[oauth browser](../../crates/net-native/src/oauth_browser.rs)
- JSON: `serde_json::from_value` が予約キーを数値へ再分類する経路を塞ぐため、Provider 登録・call・接続 offer は予約マーカーを含む JSON を拒否する strict decode を使う。[json](../../crates/protocol/src/json.rs)・[interpreter](../../crates/protocol/src/interpreter.rs)
- Worker outbound: challenge の `ChallengeError` は署名検証が成功した場合だけ Capacity 判定に使う。[outbound](../../crates/worker/src/outbound.rs)
- kind の追加で別アプリの Read 対象へ公開され得る挙動は、Content 全体への許可という仕様どおり意図したものと確認し、[仕様](../core/requirements.md#62-権限)へ明記した。実装は変更しない。
- 既知の残り: 既存 OAuth client への接続要求は name/redirect の一致だけで束縛され、認証された client 証明を要求しない（承認画面の情報量で緩和）。`decode_app_json` の入れ子走査は深さ×サイズ、owner statement の `target`/`session` は authorize 時に照合しない、`VACUUM INTO` は文字列補間、起動時の search projection 検査は未実装。ヘルパーページのブラウザ実行試験は未追加。
- 検証: `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --offline -- -D warnings`、`cargo test --workspace --offline`、`design_checks/restore_process.py`（復元後の R2 fail closed、owner-enroll、join を含む）、`connect_process.py`、`admin_process.py`、`two_process_sync.py` が成功した。復元後の R2 fail closed は `durability.rs` の回帰テストでも確認する。

### R65 — オフサイトバックアップの実運用復旧（1Password service account）

- 2026-11-22、失効した OAuth refresh token に代えて、1Password の service account token（item `xs5zpbkk5v3pgnu65rxmei7jfq` の `credential` を read-only で参照）を使う構成にした。`op read` はデスクトップアプリを経由せず、画面ロック中でも systemd oneshot から動く。
- 実 `harmion-backup@main.service` を実行し、`main/20261122T110504Z.tar.gpg`（17,870 bytes）の KV アップロードと、既存3件＋新規1件の保持を確認した。timer は enabled、次回 00:31。
- desktop app 連携は graphical session 依存で、oneshot からは `connection reset` または unlock 待ちになるため使わない。`HARMION_OP_SERVICE_ACCOUNT_TOKEN`（0600 ファイル）または `backup.env` の `OP_SERVICE_ACCOUNT_TOKEN` を使う。

### R66 — 常駐プロセスの停止処理（SIGINT / SIGTERM）

確認日: 2026-11-30。`harmiond` 以外はシグナルを処理しておらず、`wiki-server` と `mote-hud` は停止要求で socket を残したまま即死していた。`harmion-admin` は SIGINT のみで、処理中の接続を abort していた。

- `wiki-server serve`: SIGINT/SIGTERM で accept を止め、socket を削除し、接続中のクライアントを shutdown して handler を join（最大2秒）、Provider attach loop に close を送って join（最大2秒）した後に exit 0 する。`watch` の long-poll は 100ms 刻みで停止要求を見る。保存は従来どおり保存単位の atomic write で、停止時に失うのは処理中の1リクエストだけ。[main](../../apps/wiki-server/src/main.rs)・[provider_loop](../../apps/wiki-server/src/provider_loop.rs)
- `mote-hud --daemon`: SIGINT/SIGTERM で `quit()` を呼び、layer を閉じて `Shell::run` から戻った後に socket を削除する。`quit` IPC も同じ経路で socket を削除する。[main](../../apps/mote-hud/src/main.rs)
- `harmion-admin`: SIGINT に加えて SIGTERM を処理する。accept を止め、接続ごとの `graceful_shutdown` で処理中の応答を完了させ、5秒の猶予後に残りを abort する。TLS handshake 待ちも停止要求で打ち切る。[server](../../apps/admin/src/server.rs)
- `harmiond` は既存の SIGINT/SIGTERM → `runtime.shutdown()` のまま。
- 検証: `cargo test -p harmion-wiki-server -p harmion-admin -p mote-hud` が成功。実プロセスで SIGTERM 後の exit 0 と socket 削除を確認した（wiki-server、mote-hud、admin）。admin は TLS handshake 待ちの接続を保持した状態でも 4ms で終了した。停止の回帰テストとして `sigterm_stops_gracefully_removes_the_socket_and_releases_watchers` を追加した。[socket test](../../apps/wiki-server/tests/socket.rs)

### R67 — 購読の読み取りキャッシュを共通 SDK へ移動

確認日: 2026-11-30。Mote がアプリ内に持っていた `CaptureCache` を廃止し、読み取りキャッシュを共通 SDK に移した。範囲は読み取りのみで、未送信操作の永続化は含まない。

- Rust SDK: `SubscriptionCache` を追加し、認可主体（cluster/node/app）と正規化した購読条件ごとに、最後の完全な `snapshot_end` の内容と適用済みカーソル・sequence を一体で保存する。ファイルはホストが渡すディレクトリの `subscription-cache/` 配下に置き、封筒内の主体と条件を読み込み時にも照合する。保存は一時ファイル + fsync + rename。1購読 16 MiB を上限とし、超過時は以前の完全なスナップショットを残す。初期取得中は保存せず、`reset_required` の再取得も `snapshot_end` まで表示用の保存済み集合を置き換えない。[subscription_cache.rs](../../crates/client/src/subscription_cache.rs)
- 再開: 保存済み checkpoint から `Subscription::from_checkpoint` で再開し、ノードが `idle` を返しても保存済み集合を live として一度公開する。`reset_required` なら新しい購読を仮状態で開始する。[subscription.rs](../../crates/client/src/subscription.rs)
- FFI: `cacheOpen`、`cacheSubscribe`、`cacheNext`、`cacheClose` を追加。`cacheOpen` は `unavailable`（未取得）、`empty`（取得済み0件）、`ready` を区別する。[api.rs](../../crates/client-ffi/src/api.rs)・[jni.rs](../../crates/client-ffi/src/jni.rs)
- Android SDK: `Harmion.loadSaved` が `TokenStore` の現在の認可主体と `noBackupFilesDir` を渡して保存済みを復元する。`HarmionSession.observeCached` は保存済み、live、未取得を `CachedSubscriptionEvent` で公開し、変更ごとに完全なスナップショットを emit する。再承認時はアプリ側で旧主体の表示を消す。[Session.kt](../../android/sdk/src/main/java/org/harmion/sdk/Session.kt)
- Mote: `CaptureCache` とアプリ固有コーデックを削除し、`CaptureRepository` は購読条件と `Capture` への投影だけを持つ。`Saved`・`Ready`・`Unavailable` を区別し、一覧と詳細は同じ `state.captures` を使う。旧 `mote-capture-cache` は移行せず、更新後の最初の再接続で SDK キャッシュを作り直す。[CaptureRepository.kt](../../android/mote/src/main/java/org/harmion/mote/CaptureRepository.kt)・[MoteViewModel.kt](../../android/mote/src/main/java/org/harmion/mote/MoteViewModel.kt)
- 検証: `cargo test -p harmion-client`（保存・主体分離・空/未取得・上限・置換失敗・stage 未確定・round-trip の9件）、`cargo test -p harmion-sdk-native`（14件。cache_open を含む）、`cargo clippy -p harmion-client -p harmion-sdk-native --all-targets -- -D warnings`、`cargo fmt --all -- --check`、Android の `:sdk:testDebugUnitTest`・`:mote:testDebugUnitTest`・`:folio:testDebugUnitTest` が成功。
- 既知の残り: `cargo test --workspace` は `harmion-store-sqlite` の既存テスト `indexed_legacy_versions_still_migrate_after_stream_verification` と `migrates_v9_without_fabricating_evidence_and_restore_copies_only_content`（いずれも schema 19 に対して期待値 18）で失敗し、`cargo clippy --workspace --all-targets` は `apps/wiki-lsp` の既存警告で失敗する。いずれもこの変更より前の HEAD に存在する。端末実機での圏外再起動、プロセス kill 中の置換、失効・権限縮小後のキャッシュ破棄は未試験。`reset_required` は理由を区別しないため、権限縮小が判明した場合も新しい `snapshot_end` までは以前の完全な集合を表示する。旧 Mote キャッシュは編集トークンを落としていたが、SDK キャッシュは再開したカーソルと編集元を一致させるため read view をそのまま保存する。トークンは認証情報ではなく、主体分離の対象には含める。

### R68 — 敵対的レビュー後のキャッシュ並行書き込み・主体表示・再取得状態の修正

確認日: 2026-11-30。R67 の実装に対し、Rust と Kotlin/Mote を分けた独立の敵対的レビューを行い、見つかった指摘を修正した。

- Rust: 同一 principal・condition の複数ハンドルが同じ staging 名を共有して部分ファイルを rename し得る問題を修正した。staging は書き込みごとに `pid + counter` で一意にし、`0600` で作成する。購読開始時に世代を active にし、`CACHE_WRITES` の下で世代確認と書き込みを行うため、古いハンドルの完了が新しい完全版を上書きしない。rename 成功を commit point とし、directory fsync の失敗でメモリだけ旧状態に残らないようにした。`checkpoint()` 失敗時は subscription を戻す。[subscription_cache.rs](../../crates/client/src/subscription_cache.rs)
- FFI: `connectWithClient` を追加し、`ClientHandle` に認可主体を保持する。`cache_subscribe` / `cache_next` は cache の principal と client の principal が一致しなければ `cache_principal_mismatch` で fail closed にする。`cache_close` が blocking 中の `cache_next` と重なった場合は tombstone を残し、終了側が unsubscribe してハンドルを破棄する。[api.rs](../../crates/client-ffi/src/api.rs)・[jni.rs](../../crates/client-ffi/src/jni.rs)・[Session.kt](../../android/sdk/src/main/java/org/harmion/sdk/Session.kt)
- Kotlin SDK: `observeCached` は保存済み主体で cache を先に開き、認証・refresh の前に保存済み/未取得を emit する。`reset_required` では `Refetching` を emit し、旧スナップショットを残したまま live 状態を解除する。[SubscriptionCache.kt](../../android/sdk/src/main/java/org/harmion/sdk/SubscriptionCache.kt)
- Mote: preload した `AuthorizationIdentity` を保持し、接続したノードの cluster/node が異なれば表示を破棄する。`NeedsApproval`（再認可・401・invalid_grant・reauthorize）ではメモリ上のキャッシュ表示を停止する。`Saved` は `snapshotLoaded` が false のときだけ適用し、再取得中の古い保存済みで live 一覧を巻き戻さない。`Refetching` では `connection=Loading` にして書き込みを止め、watchdog を再起動する。空の保存済みは再接続スピナーではなく空状態を表示し、詳細の `selectedId` はキャッシュ復元まで消さない。[MoteViewModel.kt](../../android/mote/src/main/java/org/harmion/mote/MoteViewModel.kt)・[MoteScreen.kt](../../android/mote/src/main/java/org/harmion/mote/MoteScreen.kt)
- 検証: `cargo test -p harmion-client`（18件。cache 11件）、`cargo test -p harmion-sdk-native`（14件）、`cargo clippy -p harmion-client -p harmion-sdk-native --all-targets --offline -- -D warnings`、`cargo fmt --all -- --check`、Android `:sdk:testDebugUnitTest`・`:mote:testDebugUnitTest`・`:folio:testDebugUnitTest`、`:mote:assembleDebug` が成功。JNI の `connectWithClient` と cache 4関数のシンボルを `.so` で確認した。
- 残り: 実ノードを使った `cache_next` の resume / reset / changes の統合テスト、プロセス kill 中の置換、端末実機の圏外再起動、`:mote:assembleRelease`（offline に `compose-group-mapping` がなく R8 未到達）は未検証。`reset_required` の理由は区別できず、権限縮小が判明しても新しい `snapshot_end` までは以前の完全な集合を表示する。読み取り I/O エラーは `Unavailable` に含まれる。

### R69 — Folio の署名鍵と出荷設定

確認日: 2026-11-30。`android/folio` は CI で debug を組み立てていたが、版と署名の設定が無く release を作れなかった。アプリごとに別鍵という既存方針に合わせ、Folio 用の鍵を 1Password に登録し、`release-app.sh` から署名できる状態にした。

- `new-release-keystore.sh` を `--app <module>` で動くようにし、アイテム名・ファイル名・証明書の件名を `android/release-apps.toml` の `op_item` から導出する。`--register` は Document アイテムを作成し、keystore のバイト列・証明書 SHA-256・`pass` / `key psas` / `alias` / `cert_sha256` を読み戻して照合する。既存ファイルと既存アイテムは上書きしない。[script](../../android/scripts/new-release-keystore.sh)
- 2026-11-30、vault `harmion` に `Folio release keystore`（`folio-release.jks`、RSA 4096 / PKCS12 / alias `harmion`、証明書 SHA-256 `a07c23e99a27a6ef47e102b94ce57a5906af8fdf4c7cfb0abd1d09961c1c65a6`）を作成した。作業用の控えは `target/release-keystore/folio-release.jks`（gitignore 済み）。オフラインバックアップは owner が取得する。
- `android/release-apps.toml` に folio（`dev.satler.folio`、`folio-v*`、`ship = true`）を追加し、`android/folio/version.properties`（versionCode 1 / versionName 0.1.0）を置いた。`android/folio/build.gradle.kts` は mote と同じく version.properties の読み込み、`signingConfigs.release`、release の minify/shrink、BuildConfig を持つ。[manifest](../../android/release-apps.toml)・[gradle](../../android/folio/build.gradle.kts)
- `release-android.yml` のトリガに `folio-v*` を追加した。README の Obtainium 行は最初の `folio-v*` リリースに合わせて追加する（今は追跡先の Release が無い）。
- `release-app.sh` と `new-release-keystore.sh` は NixOS の `/run/wrappers/bin/op` を優先する。`nix develop .#android` 内の nixpkgs `op` はデスクトップアプリに接続できないため。`OP_BIN` で上書きできる。[script](../../android/scripts/release-app.sh)
- 検証: `nix develop .#android --command bash -lc './android/scripts/release-app.sh folio-v0.1.0'` が成功し、`target/release/folio-v0.1.0.apk`（13.9 MB）、mapping、`-cert-sha256.txt`、SHA256SUMS を生成した。`apksigner verify --print-certs` の証明書 SHA-256 は登録値と一致し、APK は `dev.satler.folio` / versionCode 1 / versionName 0.1.0-dev。鍵生成スクリプトは既存鍵と未知のアプリで refuse することを確認した。
- 残り: 実機へのインストールと Obtainium での更新は未確認。Play App Signing は使わない前提のまま。

### R70 — Folio Android の購読キャッシュ接続とページ削除

確認日: 2026-11-30。[status.md](../apps/folio/status.md) で残っていた FR-23（起動時のキャッシュ表示・オフライン閲覧）と FR-09/26（ページ削除）を Android に実装した。

- キャッシュ: 起動時に `Harmion.loadSaved`（kind `wiki`）を先読みし、`publish(live = false)` でページとリンク索引を復元する。接続を待たずにホーム・検索・デイリーが保存済みの内容で開く。購読は `observeCached` に切り替え、保存済みの `Snapshot` は live スナップショット前だけ適用し、`Refetching` は表示を保つ。live の後に再生された保存済みで一覧を巻き戻さない。開いているページは本文を保ったまま live の edit token に更新する。[FolioViewModel.kt](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt)
- 接続状態: 保存済みの主体と接続したノードの cluster / node が違えば先読みを捨てる。live スナップショットだけが `Ready` を立て、保存済みのみの間は接続状態を保つ。購読が落ちたときはページを残して `cached` を立て、ホームは「オフライン」と再試行を出す。拒否・承認期限切れでは保存済みの読みを取り下げる。最後に開いたページの自動復帰は live スナップショット後のみにした（保存済みの古い本文で開かない）。
- 接続の打ち切り: 実機で node サービスの再起動中に binder が返らず、Folio が「接続中」のまま残った。bind のタイムアウトは `TimeoutCancellationException`（キャンセル）として届くため、従来は失敗を表示せずジョブごと終わっていた。`runSession` 全体に20秒の watchdog を置き、`Ready` にならなければ「接続できません」を出して打ち切る。`status` と `isAuthorized` の binder 呼び出しは5秒で打ち切る。[FolioViewModel.kt](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt)
- 削除: ページメニューに「ページを削除」を追加し、`DeletePageDialog` で「元に戻せません」と確認する。`deleteContent` が受理したときだけページ・最近・下書き・履歴から除去してホームへ戻る。トークン失効（`http_400` / `http_410`）は `get` で1回だけ更新して再試行し、失敗は「削除できません」と表示する。競合中のページはノードが 403 を返すため削除できず、解決はノードアプリ（C-11）のまま。[PageChrome.kt](../../android/folio/src/main/java/org/harmion/folio/PageChrome.kt)
- ページ削除の状態整理は純粋関数 `afterDeletion` に分け、`DeletionTest` で開いているページの削除と他のページの削除を確認する。[DeletionTest.kt](../../android/folio/src/test/java/org/harmion/folio/DeletionTest.kt)
- 検証: `gradle :folio:compileDebugKotlin :folio:testDebugUnitTest :folio:lintDebug` が成功。Folio の unit テストは 179 件（24クラス）で、追加は 2 件。
- 実機: SCG30 に production 署名の debug APK を上書きインストールし、起動まで確認した。Harmion の node サービスが再起動中（`app=null`、`binder=null`）の間は Folio が接続できず、Harmion アプリを再起動すると解消した。承認は所有者認証が必要で、まだ行っていない。
- 残り: 実機で承認・機内モード起動・接続復帰・削除を通していない。オフライン中の編集は下書きに残るが、保存・作成・削除は接続が戻るまで失敗する（自動再送はエディタを閉じた状態の `retryPendingDraft` のみ）。保存済みキャッシュにはノードが発行したトークンが残るため、失効時はオンラインでの取り直しが要る。

### R71 — Folio と Mote から競合解決への導線

確認日: 2026-12-01。ノードアプリの競合解決フロー（全画面。候補選択・差分・削除競合の keep/delete/restore）に対し、Folio と Mote から content_id 付きで開く入口を追加した（FR-25・D-42・C-11）。解決操作は各アプリに持たせない。

- SDK: `NodeConflicts.open(context, contentId)` を追加した。`org.harmion.android.action.OPEN_CONFLICTS` を `dev.satler.harmion` に送り、64桁 hex の content_id だけを付ける。編集トークンや本文は渡さない。未導入・非公開なら false を返す。[NodeConflicts.kt](../../android/sdk/src/main/java/org/harmion/sdk/NodeConflicts.kt)
- Folio: ページの `conflicts` / `deletion_conflict` を項目名（本文・種類・`namespace/key`・削除と編集）で表示し、「解決」でノードアプリを開く。開けない場合は「ノードアプリを開けません」を出す。live スナップショットでは開いているページの編集トークンと一緒に競合フラグも更新する。[FolioApp.kt](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt)・[FolioViewModel.kt](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt)
- Mote: `Capture` に `conflictFields` と `deletionConflict` を追加し、read view の `conflicts` から `body` / `kinds` / `namespace/key` を取り出す。一覧の時刻の横に警告を出し、詳細に項目と「解決」を出す。Mote は解決操作を持たない。[Capture.kt](../../android/mote/src/main/java/org/harmion/mote/Capture.kt)・[CaptureRepository.kt](../../android/mote/src/main/java/org/harmion/mote/CaptureRepository.kt)・[MoteScreen.kt](../../android/mote/src/main/java/org/harmion/mote/MoteScreen.kt)
- 検証: `:sdk:compileDebugKotlin`、`:folio:compileDebugKotlin`、`:mote:compileDebugKotlin`、`:app:compileDebugKotlin`、`:folio:testDebugUnitTest`（179件）、`:mote:testDebugUnitTest`（44件。競合項目の読み取り1件を追加）、`:sdk:lintDebug`・`:folio:lintDebug`・`:mote:lintDebug` が成功。
- 残り: 実機で 2 端末の競合を作り、Folio/Mote の「解決」からノードアプリの該当 Content が開くこと、解決後に購読へ反映されることを通していない。実機のノードアプリは 2026-11-28 のビルドで `OPEN_CONFLICTS` を持たないため、先に新しいノードアプリを入れる。Folio の解決後の下書きは「読み直す／上書き」で扱い、保存するか1問だけ確認する導線は未実装。Mote は競合のある Capture を開けても、変更はノードで失敗する（解決はノードアプリ）。

### R72 — 保存応答の次トークンと Content の作成・更新時刻

確認日: 2026-12-01。Folio Android で、タイミングによって本文と `wiki.updated_at` が同時に競合する事象を受けて、原因の一部を API 側で塞いだ。編集トークンは固定 basis のままで、古い basis からの保存は受理されて競合になり得る（[app-api.md](../core/app-api.md#L27)）。同じ basis からの二重書き込みは本文も `updated_at` も競合させるため、受理された保存が必ず次の basis を返すことと、アプリが `wiki.updated_at` を書かなくて済むことを先に用意した。

- 保存 receipt の常設項目: `update_id`・`saved` に加えて `edit_token`・`created_at`・`updated_at`・`conflicts`・`deletion_conflict` を返す。`edit_token` は `view` の有無によらず返るため、`view: null`（Read なし・削除済み・8 MiB 超）でも受理済みの保存がアプリを古い basis に残さない。`view.edit_token` は互換のため残した。[app_view.rs](../../crates/protocol/src/app_view.rs)・[application.rs](../../crates/node/src/application.rs)
- receipt の大きさ: `conflicts` だけが Content の大きさに比例するため、receipt 単体で応答上限を超える場合は空にして `conflicts_omitted: true` を返す。view の予算は実際に符号化した receipt の長さから引く。[app_view.rs](../../crates/protocol/src/app_view.rs)
- 時刻: `ContentSnapshot` に `created_at` を追加し、`last_edited_at` を `updated_at` に改名した。`created_at` は root 更新（`root_id`）の `edited_at` で、履歴から導出するのでデータ移行は要らない。どちらも表示用で、因果関係や版の同一性には使わない。[content.rs](../../crates/domain/src/content.rs)・[lib.rs](../../crates/domain/src/lib.rs)
- 公開: read view のトップレベルに `created_at` / `updated_at` を符号付き UTC マイクロ秒の10進文字列で出す（JS の丸めを避ける）。query・subscribe・get_conflicts は同じ read view を使うので自動的に載る。export の `content` には `created_at` を追加し、`last_edited_at` は同じ値のまま残した。[app_view.rs](../../crates/protocol/src/app_view.rs)・[export.rs](../../crates/protocol/src/export.rs)
- 文書: App API の取得・保存節、domain の時刻の節、export-v1、要件の取得項目に反映した。
- 検証: `cargo fmt --all -- --check`、`cargo clippy -p harmion-domain -p harmion-protocol -p harmion-node -p harmion-store-sqlite -p harmion-net-native --all-targets -- -D warnings`、`cargo test --workspace` が成功。receipt の常設項目と `view: null` でも次トークンが残ることを `app_view` と `large_reads` のテストで確認した。`created_at` が root に留まることを domain のテストで確認した。
- 残り: SDK・Folio が receipt の新項目を使い、同一 `request_id` での再送、保存の単一飛行化、`wiki.updated_at` の書き込み削除、`updated_at` を API の値へ切り替える作業（次段）。真の並行編集が競合すること自体は仕様どおりで変わらない。
- 追記（同日）: 保存応答の `view` にも `edit_token` を残した（read view は取得経路によらず同じ形にする）。receipt のトップレベルは `view` が落ちたときのためのもの。SDK は receipt の `edit_token`・`created_at`・`updated_at`・`conflicts`・`deletion_conflict` と `conflicted` を公開し、`view` はノードが返したまま渡す。[Session.kt](../../android/sdk/src/main/java/org/harmion/sdk/Session.kt)・[SaveResultTest.kt](../../android/sdk/src/test/java/org/harmion/sdk/SaveResultTest.kt)
- 追記の検証: `cargo fmt --all -- --check`、clippy（domain・protocol・node・store-sqlite・net-native、`-D warnings`）、`cargo test -p harmion-domain -p harmion-protocol -p harmion-node -p harmion-store-sqlite -p harmion-net-native`（実 TLS 含む）、`gradle :sdk:testDebugUnitTest` が成功。
- 追記（同日）: Folio Android を新しい書き込み経路へ移した。保存・タイトル変更・プロパティ・埋め込みは `wiki.updated_at` を書かず、一覧の日時は read view / receipt の `updated_at`（無ければ旧ノードの属性）を使う。保存の basis はキー入力時ではなく書き込みロック取得後に state から読み、直前の保存が返した `result.editToken` を次の basis にする。デバウンスの取り消しで飛行中の保存を捨てない（書き込みは viewModelScope の別ジョブ）。`saveAttempt` は本文変更・外部変更・エディタを閉じた後の追い書きを弾き、タイトルとプロパティは本文を送らない（本文の偽の候補を作らない）。「上書き」は `get` で新しい basis を取ってから書くので、競合ではなく本当に置き換える。下書きは `request_id` を保持し、再送・再起動・終了時の flush が同じ request を再送する。[FolioViewModel.kt](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt)・[DraftStore.kt](../../android/folio/src/main/java/org/harmion/folio/DraftStore.kt)・[Page.kt](../../android/folio/src/main/java/org/harmion/folio/Page.kt)
- 追記の検証: `gradle :folio:testDebugUnitTest :folio:lintDebug`（187件。日時の view 優先と旧ノードのフォールバック2件を追加）、`:mote:compileDebugKotlin`、`:sdk:testDebugUnitTest` が成功。
- 残り: 実機で2端末の同時編集と、同期中に保存が重なる状況を通していない。本文の `request_id` 再送は、応答が失われた後に同じ本文を再送した場合だけ receipt を引き当てる（新しい本文は新しい更新）。
### R73 — 敵対的セキュリティ・堅牢性レビュー

確認日: 2026-12-01。core、harmiond、Cloudflare Worker、Android node の4領域を独立に敵対的レビューした。Critical 0、High 5、Medium 15、Low 24。指摘、攻撃前提、修正案、既知残件の再評価は [2026-12-01-adversarial-security-review.md](2026-12-01-adversarial-security-review.md) に置く。コードは未修正。

- High: OAuth redirect のポート無視（H-01）、認証前の接続スロット枯渇（H-02）、Provider 送信の無制限キュー（H-03）、Worker の未認証 body 滞留（H-04）、Interpreter 入力の実体化順序（H-05）。
- 再評価: R64 の OAuth client 束縛は H-01 で悪化。R64 の `decode_app_json` と `connect-start` の 60回/分は未解消。R68 の staging 一意化は確認、symlink 検証は残る。
- 未実施: 攻撃実行、負荷試験、実 Cloudflare / Android 実機での確認。

### R74 — 敵対的レビューの High 修正

確認日: 2026-12-02。R73 の High 5件を修正した。Medium 以降は未着手。

- H-01: OAuth redirect を正規化した完全な URL（port 含む）で比較し、code と decision には登録済み redirect を使う。[oauth.rs](../../crates/node/src/oauth.rs)
- H-02: App/OAuth/admin/Peer の接続 permit を 128 に広げ、TLS ハンドシェイクと HTTP header に 10 秒の期限を追加した。リクエスト処理は別の 16 permit で制限し、枯渇時は 503。残る局所 DoS は負荷試験で確認する。[app.rs](../../crates/net-native/src/app.rs)・[oauth_browser.rs](../../crates/net-native/src/oauth_browser.rs)・[server.rs](../../apps/admin/src/server.rs)・[peer.rs](../../crates/net-native/src/peer.rs)・[peer_v2.rs](../../crates/net-native/src/peer_v2.rs)
- H-03: Provider 送信を bounded channel（16 件）にし、attach/エラー応答は 5 秒、invoke の送信は呼び出しの期限内に制限した。[service.rs](../../crates/net-native/src/interpreter/service.rs)
- H-04: Worker の直列化キューを 8 件に制限し、枠を取ってから body を読む。[worker.js](../../deploy/cloudflare/src/worker.js)
- H-05: `MAX_CALL_CONTENTS = 256` と clone 前のサイズ見積りを追加した。[invocation.rs](../../crates/node/src/interpreter/invocation.rs)・[interpreter.rs](../../crates/protocol/src/interpreter.rs)
- 検証: fmt、clippy（node・protocol・net-native・admin・store-sqlite、`-D warnings`）、`cargo test -p harmion-node -p harmion-net-native -p harmion-admin`、`cargo test -p harmion-protocol`、`cargo test -p harmion-store-sqlite --test application --test connect`、`node --check` が成功。

### R75 — 敵対的レビューの Medium 修正

確認日: 2026-12-02。R73 の Medium 15件を修正した。Low は未着手。

- M-01: `connect-start` の容量時に最古の未承認 pending を追い出し、burst を 8回/分に下げた。[connect.rs](../../crates/node/src/connect.rs)・[connect.rs](../../crates/net-native/src/connect.rs)
- M-02/M-03/M-12/M-13: Worker の outbound 応答を 4 MiB + 16 KiB で打ち切り、管理 API は bearer 検査後に store を開き、Peer 入口は frame decode 後に開く。再 provisioning は既存 pin の部分集合だけ許可し、`/admin/reset-transport` で challenge generation を再生成する。[host-api.js](../../deploy/cloudflare/src/host-api.js)・[do_bridge.rs](../../crates/worker/src/do_bridge.rs)・[provisioning.rs](../../crates/node/src/provisioning.rs)
- M-04: 管理セッションは `SHA-256(token)` を相関 ID として送る。[server.rs](../../apps/admin/src/server.rs)
- M-05〜M-08: Android の `ensureRunning` に期限付き参照、承認 token の再利用と追い出し、release の certificate property 強制、承認済み connection の package/cert 束縛を追加した。[HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt)・[ApprovalRegistry.kt](../../android/app/src/main/java/org/harmion/android/approval/ApprovalRegistry.kt)・[build.gradle.kts](../../android/sdk/build.gradle.kts)
- M-09/M-10: `risk()` の default を Owner にし、既知の操作を明示。`get`/`save` は認可の事前検査と 64 MiB の履歴上限を先に適用する。[owner.rs](../../crates/protocol/src/owner.rs)・[application.rs](../../crates/node/src/application.rs)
- M-11/M-14/M-15: 起動時の host admin grant 復元を attenuation 対応にし、`owner-recover` を `--recovery-code-file` に変更し、CLI の R2 承認に内容要約を付けた。[runtime.rs](../../crates/runtime/src/runtime.rs)・[cli.rs](../../apps/cli/src/cli.rs)・[main.rs](../../apps/cli/src/main.rs)
- 検証: fmt、clippy（protocol・node・runtime・store-sqlite・admin・cli・net-native、`-D warnings`）、`cargo test -p harmion-protocol -p harmion-node -p harmion-runtime -p harmion-net-native -p harmion-admin`、`cargo test -p harmion-store-sqlite --test application --test connect --test provisioning --test large_reads`、Android `:app:testDebugUnitTest`・`:sdk:testDebugUnitTest`・`:app:lintDebug`・`:sdk:lintDebug`、release dry-run、`node --check`、`design_checks/oauth_process.py`・`connect_process.py`・`admin_process.py` が成功。
- 残り: Worker の実 Cloudflare 応答サイズ、isolate 単位キャッシュ、実 ClockReversal 復旧、Android 実機の承認・再接続は未確認。

### R76 — 敵対的レビューの Low 一部修正

確認日: 2026-12-02。R73 の Low のうち、作業単位の小さい9件を修正した。

- L-01/L-02: バックアップ保持は1世代以上を必須にし、アップロード直後のキーを削除しない。`backup.env` は 0600 で先に作る。[harmion-backup.sh](../../deploy/backup/harmion-backup.sh)・[linux-service.md](../ops/linux-service.md)
- L-08/L-09: Worker の cursor 更新を delete→insert にし、Peer 入口の query 拒否と `no-store` を追加した。[store.rs](../../crates/worker/src/store.rs)・[worker.js](../../deploy/cloudflare/src/worker.js)
- L-10/L-12/L-13: SSHSIG の `reserved` 非空を拒否し、`count_visible` を saturating にし、回復コードを `ct_eq` で比較する。[sshsig.rs](../../crates/node/src/sshsig.rs)・[subscription.rs](../../crates/node/src/subscription.rs)・[owner.rs](../../crates/node/src/owner.rs)
- L-20/L-22: 同一 UID では承認済み package を優先し、Peer コードの展開を 1 MiB で制限する。[HarmionNodeService.kt](../../android/app/src/main/java/org/harmion/android/service/HarmionNodeService.kt)・[Qr.kt](../../android/app/src/main/java/org/harmion/android/ui/Qr.kt)
- 保留: L-03〜L-07、L-11、L-14〜L-19、L-21、L-23、L-24。
- 検証: `bash -n`、fmt、clippy（node・worker、`-D warnings`）、`cargo test -p harmion-node -p harmion-worker`、wasm check、Android tests/lint、`node --check` が成功。

### R77 — refresh 応答喪失後の再認証と HUD 一覧の時刻位置

確認日: 2026-12-02。Mote HUD の更新後に「Mote の認証がありません／再接続」になる事象を追った。手元の `mote-credentials.json` は残っていたが、対応する OAuth の family がノード側から消えており、アプリ自体は有効だった。refresh token は使用のたびに回転し、消費済み token の再送は系列全体の失効になるため、ノード再起動や suspend で refresh 応答を取りこぼした後の再試行が再利用と判定された事故と判断した。

- ノード: 消費時刻 `used_at` を `oauth_refresh` に保存し（schema v21）、消費から120秒以内の再送は応答喪失からの再試行として同じ系列で新しい組を発行する。120秒を超えた再送は従来どおり系列を失効させる。猶予は直前の回転を取りこぼした場合だけを想定し、access token の寿命（10分）より短い。[oauth.rs](../../crates/node/src/oauth.rs)・[store-sqlite/oauth.rs](../../crates/store-sqlite/src/oauth.rs)・[store-sqlite/lib.rs](../../crates/store-sqlite/src/lib.rs)
- 契約: [app-api.md](../core/app-api.md#6-oauthとローカル構成) のトークン節と D-45 に、120秒の再送猶予と、盗難検知が最大120秒遅れることを記した。
- HUD: 一覧の時刻を固定幅のまま行の高さいっぱいの垂直中央に置いた。1行の行も複数行の行も時刻だけを中央にし、本文と末尾は1行目に揃える。[main.rs](../../apps/mote-hud/src/main.rs)
- 検証: `cargo fmt --all`、`cargo clippy -p harmion-node -p harmion-store-sqlite -p harmion-worker -p mote-hud --all-targets -- -D warnings`、`cargo test -p harmion-node`、`cargo test -p harmion-store-sqlite`（v20→21 の列追加を含む `--test startup` 8件）、`cargo test -p mote-hud`（17件）が成功。`--snapshot` と niri 上の実画面（scale 1.3）で、時刻が行の中央に来ることを確認した。
- 残り: 既に family が失効した credential は復旧できないため、その場合は `mote connect` で一度承認し直す。新しいノードを起動するまで schema は v20 のまま。

### R78 — 再接続後の旧接続と管理画面の「接続済み」

確認日: 2026-12-02。Mote を再接続すると、古い OAuth アプリと接続要求が管理画面の「接続済み」に残り、使えない接続が増える問題を直した。再接続は毎回新しい client を登録し、完了した接続要求を管理画面がすべて「接続中」と表示していた。

- 再接続: 新しい credential を保存する前に、保存済みの旧 client を `revoke-self` で失効させる（best-effort）。`revoke-self` は旧 credential の refresh を使うため、新 credential の保存後ではなく保存前に呼ぶ。失敗しても新接続は成立し、旧系列は最長30日で期限切れになる。[main.rs](../../apps/mote/src/main.rs)
- `connect-list`: 完了した接続要求に `active` を付ける。app が revoked/expired でなく、期限内の OAuth family を持つ場合だけ true。[oauth.rs](../../crates/node/src/oauth.rs)・[connect.rs](../../crates/net-native/src/connect.rs)
- 管理画面: 「接続済み」は `active` の完了要求（と承認済み）だけにし、系列を失った完了要求は「接続履歴」へ「失効」として出す。既存の使えない2件も自動で失効側に落ちる。履歴は7日で prune される。[Apps.svelte](../../apps/admin/ui/src/pages/Apps.svelte)・[Admin Connections](../../apps/admin/ui/src/pages/Connections.svelte)・[format.ts](../../apps/admin/ui/src/lib/format.ts)
- 検証: `cargo fmt --all`、clippy（net-native・node・store-sqlite・worker・mote、`-D warnings`）、`cargo test -p harmion-store-sqlite --test application replaying`（family の有無を含む）、`cargo test -p harmion-net-native connection_json`、`npm run check`（0 errors）、`npm run build`、`nix build .#mote-hud .#harmiond` が成功。`harmion connect-list` で現行 Mote が active、旧 Mote（family なし）が inactive になることを確認した。
- 残り: 管理画面の実表示はセッションがロック中だったため未確認。`harmion-admin run main` で開いて「アプリ」の接続済み／履歴を確認する。既存の失効した接続要求は履歴に残り、7日で消える。即時削除の導線は未追加。

## 2026-12-03 — C-9 / W-5 Folio Android の画像添付

API 36 の隔離したエミュレータで、通常の wiki 読み書き権限を承認し、デイリーのページメニューから端末内の SVG を挿入した。ノードへの保存失敗時は原本と本文が下書きに残り、ノード更新後に同じ下書きを保存できた。SQLite の原本は1件、保存済みの下書き用原本は0件。Folio の再起動後に本文中の SVG を表示し、中央と背景の画素が元ファイルの指定色と一致することを確認した。

HTTPS App API のテストは通常アプリの原本登録・一括保存・取得と、失敗時のロールバック、再送、所有者 Export を通す。native と Worker の同期を検証するテストには、一方だけが接続を開始して双方の原本を複製するケースがある。

同じラウンドで同期した送信元を停止し、受信ノード側で複製済み Content の ID から原本を取得するテストも通した。Android は arm64-v8a・x86_64 向け release ビルド、Folio・SDK の単体テストを実行した。Worker はローカルのストア・同期テストと wasm32 ビルドで確認した。

## 2026-12-04 — C-9 / W-5 画像添付のレビュー修正

Worker の同期テストで双方に別々の 10 MiB の原本を置き、署名付き交換 25 回ごとにストアを開き直した。送受信とも最後の保存済みチャンクの続きから再開し、両方の原本が一致した。ローカル workerd とネイティブノード間では TLS 経由のレコードの送受信を確認した。

App API では原本が欠けている要求、再送時に画像情報を変更した要求、読取権限がない書き手からの競合する保存要求を検査した。Folio の描画テストではテキストだけの SVG が可視画素を持つことを確認した。

## 2026-12-04 — M-4 Mote Android の Wiki 送信

API 36 の隔離したエミュレータで `capture`・`attachment` の read / write と `capture-copy` の write を承認した。Inbox の本文だけの投稿と写真だけの投稿を選択し、「昨日」に送った。ノードには `wiki`・`capture-copy` の集約が1件あり、`wiki.daily-ext-date` は `2026-12-03` だった。本文には作成時刻順の元投稿リンク2件と既存画像の埋め込みが含まれ、画像原本は1件、アーカイブ済みの元投稿は2件だった。

カレンダーからも送信し、元投稿が Inbox から外れると選択が終了することを画面で確認した。Mote のデバッグビルドと単体テスト57件が成功した。応答を失った集約保存の再送では同じ JSON を使い、アーカイブ応答の喪失で中断した場合は記録済みの分を飛ばすことを、ジャーナルの再読込を含む単体テストで確認した。Folio のデイリー表示と HUD の操作は後続の作業。

## 2026-12-04 — M-4 / W-3 Folio Android と HUD の接続

Wayland の HUD から本文だけの投稿と写真だけの投稿を昨日に送り、独立したノードで元の2件がアーカイブされたことを確認した。Folio Android の既存のテンプレート設定で利用者が指定した collection を使い、昨日のページに本文と写真が表示され、時刻リンクから元の短文を汎用の読み取り専用ビューで開けた。テンプレート変数は生成時に置換した。collection の条件解析と結果順、正規 ID 抽出は `wiki-core` に置いた。

隔離したノードで応答喪失を模して、受理済みの集約の保存要求を未確認のジャーナルに戻して HUD を再起動した。同じ要求の再送を確認し、集約は重複しなかった。保存済み OAuth scope に `capture-copy` が無い場合でも、Harmion の現在の権限が許可していれば HUD から送れた。ノードの権限から `capture-copy` を外すと HUD が再承認を案内した。Folio と Mote の Android 単体テスト（211件、57件）、Rust の関連クレートのテストと Clippy が成功した。

Wayland 上で HUD の「処理」から対象の Capture を選択済みにして複数選択へ移った。全3件を選択した状態でも、チェックを保ったままカーソル行の背景と左端のアクセントが移動した。別の隔離ノードでは「処理」から選択を始めて2件を昨日へ送り、集約1件の本文と掲載日、選んだ2件のアーカイブ、残り1件の Inbox 残留を確認した。

## 2026-12-07 — C-8 一括保存の受付ノード

native HTTPS App API から、選択時の本文のコピー作成と、同時編集済みの元投稿のアーカイブ属性変更を一緒に受理した。同じ本文への並行編集は409で全却下し、同じ要求の同時送信では更新が一組だけ増える。SQLite のテストではコミット直前・直後に子プロセスを終了し、再オープン後に0件か全件と receipt が残ることを確認した。[API 契約](../core/app-api.md#一括保存)・[HTTPS テスト](../../crates/net-native/tests/app_https.rs)・[永続化テスト](../../crates/store-sqlite/tests/application/tokens_batch.rs)

## 2026-12-09 — Mote の画像コピーと HUD 長文行

HUD の一覧で、本文を測った幅と描画幅が数 px ずれて4行目が行の下端で切れる問題を直した。本文ノードを行数の計算に使った幅で描き、アーカイブ済み・字数付きの232字の Capture を scale 1.3 の snapshot で描画し、3行＋`…`に収まることを確認した。詳細の写真も `Gallery` の読み込み完了で再描画されるようにした。

HUD は詳細フッター・処理シート・コマンドメニューに「画像をコピー」を追加し、一覧の選択中は `y` で原本を `wl-copy` に渡す。写真付き Capture で `wl-paste --list-types` が `image/jpeg` を返し、1080×2340 の原本が取れることを確認した。Android は写真の長押しで原本を FileProvider の content URI としてクリップボードに置く。エミュレータで下書き写真の長押しから cache の原本と Android 13 のクリップボードプレビューを確認した。

検証: `cargo test -p mote-hud`（25件）、`cargo clippy -p mote-hud --all-targets -- -D warnings`、`gradle :mote:testDebugUnitTest :mote:assembleDebug`（Rust の JNI は既存を使用）。

## 2026-12-09 — HUD の画像コピーを Firefox で貼れる形に

HUD の画像コピーが `image/jpeg` のまま `wl-copy` に渡していたため、Firefox の貼り付けでは画像が Web コンテンツに現れなかった。クリップボードへは PNG に変換して渡すようにした。PNG 以外は再エンコードし、HEIC / AVIF は ImageMagick、長辺は 4096 px に収める。ハッシュ検証は元の原本に対して続ける。[photos.rs](../../apps/mote-hud/src/photos.rs)・[hud.md](../apps/mote/hud.md#42-詳細720800)

検証: `cargo test -p mote-hud`（27件）、`cargo clippy -p mote-hud --all-targets -- -D warnings`。写真付き Capture の詳細から `y` で `image/png` の 1080×2340（447,540 bytes）が取れ、Firefox の貼り付けテストページで `types: ["Files"]` / `file:image/png` として貼れることを確認した。

## 2026-12-20 — harmion-client の App API 追従

App API に追加された同期フロンティアと、クライアントのエラー・型付き結果をそろえた。

- protocol に `frontier` の wire 型（`Frontier`、`FrontierWaitRequest`、`FrontierWait`）と厳密なJSON符号化・復号を追加し、node のフロンティア実装を protocol の型へ寄せた。Rust SDK に `Client::frontier()` と `Client::frontier_wait(&Frontier, Option<u64>)` を追加し、`FrontierWait::ACCEPTED` / `TIMED_OUT` を返す。[frontier.rs](../../crates/protocol/src/frontier.rs)・[frontier.rs](../../crates/client/src/frontier.rs)
- `Error::Http(u16)` を `Error::Api(ApiError)` に置き換えた。`ApiError` は HTTP ステータス、本文の `error` コード（`ApiErrorCode`、未知コードは `Other`）、一括保存の `index`、応答本文を保持し、`Error::status()`・`Error::api_code()`・`ApiError::json()` で確認できる。失敗した App API 応答の本文を失わないよう呼び出し元を移行した。[error.rs](../../crates/client/src/error.rs)
- `ReadView`・`SaveResult`・`ConflictView` にJSONからの復号を追加し、`Client::get_view`・`get_view_read_only`・`save_result`・`query_views*`・`conflicts`・`inspect` を追加した。旧ノードの欠落 `body_update_id` は `None`、表示専用ビューの欠落 `edit_token` は `EditToken::none()`、receipt の `view_error` / `conflicts_omitted` も保持する。既存の `call` / `get` / `save` / `query` は JSON 値を返す経路として残した。[app_view.rs](../../crates/protocol/src/app_view.rs)・[view.rs](../../crates/client/src/view.rs)
- 監査: App API のうち `conflicts`・`inspect` はクライアントの型付きメソッドが無かったため追加した。`original-prepare` / `original-commit`、`identity` / `capabilities`、管理操作は引き続き汎用 `call` 経由で利用できる（Android FFI のエラーコード `http_<status>` は維持）。
- 検証: `cargo fmt --all -- --check`、`cargo clippy -p harmion-protocol -p harmion-client -p harmion-node -p harmion-net-native -p harmion-sdk-native -p mote -p mote-hud -p harmion-wiki-server -p harmion-admin --all-targets --offline -- -D warnings -A deprecated`、`cargo test -p harmion-protocol -p harmion-client -p harmion-node -p harmion-net-native -p harmion-sdk-native -p mote -p mote-hud -p harmion-wiki-server -p harmion-admin --offline` が成功。frontier 統合テストで型付き取得・待機と `frontier_epoch_mismatch` / `not_found` / `frontier_capacity` などのコード保持を、App HTTPS テストで型付き get/save/query/conflicts/inspect を確認した。

### R79 — Interpreter v2 の契約適合と一斉移行

確認日: 2026-12-30。`feat/interpreter-v2` を `main` へ合流（マージ `955f6cb`）し、Interpreter を v2 契約へ移行した。R52〜R55・R64・R74 は v1 時点の記録としてそのまま残し、v2 の根拠は本項と [interpreter-v2.md](../../contracts/interpreter-v2.md) に置く。

- 契約: capability 委譲（呼び出し元は `input` だけを渡し、Provider は登録元アプリの資格情報と `reads` で読む）、`provide_patterns`/`call_patterns` の対称なパターン認可、`reads ⊆ Read<Filter>` の検査、`revoked` tombstone と `expected_manifest_digest` 付き R2 承認、統合接続 v3、単一 WS 多重化・`manifest_digest` 束縛・drain/detach・`displays[]`・`interpreter-watch` を実装した。主なコミットは `c42d52b`・`328a7c7`・`631f39b`・`a827457`・`cfa0c00`・`4fffa8b`・`884cc33`・`ac3b2c5`・`073423b`・`62c6207`・`ef6811a`・`20a2102`・`8b23baa`。
- 監査①②の修正: `77fad99`（v25→v26 移行・tombstone・プロトコル上限）、`c489e9a`（Provider キュー・watch 分離・チャンク検証・RefreshGate）、`4190da2`（GUI 表示・同時実行上限・wiki-server/LSP ライフサイクル）を入れた。`20a2102` は承認画面の制御文字・bidi 無害化、tombstone と置換の警告、Android 接続承認の `ApprovalActivity` への一本化と fail closed を行う。
- 文書整合: [interpreter-v2.md](../../contracts/interpreter-v2.md) の `tombstone` の有効条件、制御文字・bidi 制御文字の拒否範囲、Android 承認画面の委譲明示、[owner-auth.md](../core/owner-auth.md) の `audit_valid` 全チェーン検証、[app-api.md](../core/app-api.md) の OAuth 厳格単一回転と owner-enroll bootstrap 条件を実装に合わせた。経緯は [2026-12-30-interpreter-v2-and-audit-hardening.md](2026-12-30-interpreter-v2-and-audit-hardening.md) に記録した。
- 検証根拠: `main` 合流時点（2026-12-30）のベースラインは Rust 1,993 passed / 1 skipped、Android 602 passed、doc-links 995。契約まわりは [crates/protocol/src/interpreter.rs](../../crates/protocol/src/interpreter.rs) の単体テスト、[crates/net-native/tests/connect_flow.rs](../../crates/net-native/tests/connect_flow.rs) の統合接続、[crates/store-sqlite/tests/interpreter.rs](../../crates/store-sqlite/tests/interpreter.rs) の v26 移行テスト、[apps/wiki-server/src/provider.rs](../../apps/wiki-server/src/provider.rs) の built-in Provider テスト、[android/app/src/test/java/org/harmion/android/ui/InterpreterAdminTest.kt](../../android/app/src/test/java/org/harmion/android/ui/InterpreterAdminTest.kt)・`FormatTest`・`ApprovalLauncherTest` で確認した。

### R80 — Sync / iroh / Worker DO の敵対的監査修正

確認日: 2026-12-30。同期・接続・Cloudflare DO の指摘を修正した。

- Worker DO 入口（`e549428`）: frame の署名検証を `active_member` の評価より先に行い、未認証の Data frame が membership 評価を駆動しないようにした。durable pin の解決を先にし、pin 不在は 403、storage 失敗は 503。`storage.sync()` は失敗時に schema token を回転させるヘルパーへ集約し、challenge 消費後の flush と部分コミット時の flush を `finally` で保証した。
- DO storage / outbound（`fbb5fc8`）: outbound の peer 列挙・対象解決で storage/corrupt log の失敗を伝播し、退役・非 `SignedHttps`・期待された不参加だけをスキップする。DDL 初期化を含む書き込みは `wrote` として flush する。読み取り専用コマンドと `OriginalOffer`/`OriginalList`/`OriginalChunk` は書き込みとして扱わない。
- iroh ALPN と接続上限（`bd6330a`）: 現行は `harmion/peer/2` を優先し、旧ノード向けに `harmion/peer/1` へフォールバックする。v2 は1接続を複数交換に再利用し、v1 は1接続1交換で閉じる。接続上限・再試行・スケジューラの直列化も整理した。
- 検証根拠: [crates/worker/tests/worker_store.rs](../../crates/worker/tests/worker_store.rs)、[crates/net-native/tests/iroh_sync.rs](../../crates/net-native/tests/iroh_sync.rs)・`transport_reuse.rs`・`sync_capacity.rs`、[crates/runtime/tests/lifecycle.rs](../../crates/runtime/tests/lifecycle.rs)。文書は [cloudflare.md](../core/cloudflare.md) と [peer-v1.md](../../contracts/peer-v1.md) を更新した。

### R81 — セキュリティ監査修正（OAuth・owner-enroll・監査・DoS）

確認日: 2026-12-30。`0c19991` で Security 監査の指摘を修正した。

- OAuth refresh token は厳格単一回転へ変更した。消費済み token の再提示は family 全体を即時失効させ、120 秒以内の再送を受理する猶予を削除した。refresh の期限・client・grant 検査の順序も見直した。クライアントは消費済み token を自動再送しない。
- 管理プレーンの `owner-enroll` bootstrap は `enforce=0` かつ credential 0件のときだけ許可した。restore 後（`enforce=1`・0件）は offline 再登録専用とし、未署名の管理プレーン登録を拒否する。
- `owner_audit` は genesis から全チェーンを検証し、表示一覧は最新32件に限るようにした。未認証公開エンドポイント（`oauth-token`・`connect-*`）は認証済み App API と別のスロットにし、本文読み取りに30秒のタイムアウトを設けた。
- 検証根拠: [crates/net-native/tests/management_auth.rs](../../crates/net-native/tests/management_auth.rs)、[crates/net-native/tests/app_resume.rs](../../crates/net-native/tests/app_resume.rs)、[crates/store-sqlite/tests/owner.rs](../../crates/store-sqlite/tests/owner.rs)、[crates/store-sqlite/tests/connect.rs](../../crates/store-sqlite/tests/connect.rs)。文書は [app-api.md](../core/app-api.md) と [owner-auth.md](../core/owner-auth.md) を更新した。

### R82 — Android 監査修正（single-flight refresh・ハンドル解放・WorkManager）

確認日: 2026-12-30。`8bc35ca`・`e3e5d8b` で Android SDK とアプリの指摘を修正した。

- SDK refresh: 認証主体（cluster・node・client）ごとのプロセス横断 Mutex で単一飛行にし、refresh 前に TokenStore を読み直して他セッションが更新済みならその値を採用する。TokenStore は IO スレッドで同期 commit する。
- ハンドル: native client・購読・キャッシュのハンドルを `SessionResource` として登録し、フロー終了時に購読解除→キャッシュ close→client close の順で冪等に解放する。セッション close 時は残りをまとめて解放し、キャンセル・失敗経路でもリークしない。
- アプリ: 状態ポーリングを 2秒→10秒→30秒へ適応し、WorkManager の制約を Wi-Fi のみ/非従量制/ローミング/バッテリーで具体化した。ネットワーク復帰・アプリ接続の同期トリガは設定スイッチを尊重し、同期ポリシー更新の失敗は次回に再試行する。KeepAlive は表示状態の `distinctUntilChanged` で単一更新にした。
- 検証根拠: `android/sdk` の `SessionRefreshTest`・`TokenStoreTest`・`SessionRecoveryTest`、`android/app` の `StatusPollingTest`・`SyncSchedulerTest`・`SyncTriggersTest`。文書は [node/design.md](../apps/node/design.md) を更新した。

### R83 — Folio Desktop の保存・競合修正と `editor_proof/` 分割

確認日: 2026-12-30。`521654f` で保存・競合リロード・スナップショットカーソル・メタデータ上書きの不具合を修正し、`3b6b312` で `editor_proof` を分割した。

- 競合リロード: 「読み直す」は新しい revision に加え、同一 revision でもサーバ内容が保存済みと異なっていれば install する。同一 revision かつ未変更のときだけ「新しい版が見つかりません」とする。
- 保存・メタデータ: 競合 receipt で下書きの base revision を保持し、表題・タグ・別名・形式・言語・extra を含む保存済みメタデータを更新する。結果不明の再送は同じ `request_id` を使い、既存他端末のメタデータ上書きを防ぐ。スナップショットカーソルと購読の不具合も修正した。
- 構成: `editor_proof.rs` から `editor_proof/embed/{attachment,body,page,widgets}.rs` と `editor_proof/table.rs` を分離した。
- 検証根拠: [apps/wiki-gui/src/folio/tests/mod.rs](../../apps/wiki-gui/src/folio/tests/mod.rs)、[apps/wiki-gui/src/source/tests.rs](../../apps/wiki-gui/src/source/tests.rs)、[apps/wiki-server/src/store/tests.rs](../../apps/wiki-server/src/store/tests.rs)。文書は [folio/status.md](../apps/folio/status.md) を更新した。

### R84 — harmion CLI の Content 属性編集

確認日: 2026-12-31。管理 CLI から Content の属性を非対話で編集できるようにした。

- `harmion content attr set/unset/list <ID>` を追加した。set/unset は現在の Content を `get` で取得して編集トークンと revision を取り、対象属性だけの `Command::Edit` 差分を保存するため、本文・kinds・他の属性は省略されて保持される。値は既定で文字列、`--json` で null・真偽値・数値・配列・オブジェクトを TUI と同じ JSON 変換で解釈する。現在値と同じ set と存在しない属性への unset は保存せず `changed: false` を返す。
- 属性キーは `NAMESPACE.KEY` 形式とし、key を `[A-Za-z][A-Za-z0-9_.-]{0,63}`、namespace を空白・制御文字なしに検証する。`content create` に `--attr NAMESPACE.KEY=VALUE` と `--attr-json NAMESPACE.KEY=JSON` を追加した。属性の JSON 変換とキー検証は [apps/cli/src/attr.rs](../../apps/cli/src/attr.rs) に集約し、TUI の属性編集と同じ実装を使う。
- 保存要求は送信前に 0600 で永続化する。要求ファイルを省略した場合は runtime directory に保存し、出力の `request_file` で再送に使うパスを返す。
- 検証根拠: [apps/cli/tests/content_attr.rs](../../apps/cli/tests/content_attr.rs) の結合テストで、実ノード管理サーバーに対する set / unset / list、本文・kinds・他属性の保持、`--json` の型、省略時の要求ファイル、不正キーと不正 JSON の拒否を確認した。`cargo nextest run -p harmion`（94 passed）、`cargo clippy -p harmion --all-targets -- -D warnings`、`cargo fmt --all -- --check` が成功した。文書は [docs/ops/native-quickstart.md](../ops/native-quickstart.md) と [docs/core/node-management.md](../core/node-management.md) を更新し、`Cargo.nix` を crate2nix で再生成した。

### R85 — `harmion-settings` 共通スキーマと `jiff` 時刻計算

確認日: 2026-12-31。Harmion 全体の設定スキーマと、タイムゾーン・論理日（`HH:MM`）計算の共通実装を追加した。Folio / Mote の UI・OAuth grant・旧 `folio-settings` 削除はまだ切り替えていない。

- Rust: 新規クレート [crates/settings](../../crates/settings)（`harmion-settings`）に、kind `harmion-settings` と属性キー定数（`harmion.timezone` / `harmion.day-start` / `folio.daily-template` / `folio.new-page-template` / `folio.home-sort`）、`updated_at` 降順・Content ID 昇順のキー単位マージ `resolve_settings`、`parse_day_start` / `format_day_start`、`validate_timezone` / `resolve_timezone`、`logical_date`、`format_local_hhmm`、`format_local_now`、`millis_until_next_day_boundary` を実装した。日時処理は `jiff`（`std` / `tz-system` / `tzdb-bundle-always`）だけを使う。`jiff` を workspace 依存に追加し、`Cargo.nix` を crate2nix で再生成した。`harmion-wiki-core`・`mote-core` から re-export し、`mote-hud` からも参照できる。
- Android: [android/sdk](../../android/sdk/src/main/java/org/harmion/sdk/HarmionSettings.kt) の `org.harmion.sdk` に等価な定数・`resolveSettings`・`parseDayStart`・`formatDayStart`・`validateTimezone`・`resolveTimezone`・`logicalDate`・`formatLocalHhmm`・`formatLocalNow`・`millisUntilNextDayBoundary` を `java.time` で実装し、`:sdk:testDebugUnitTest` でテストした。`:sdk` を共有する `android/folio` と `android/mote` から参照できる。
- テスト: Rust [crates/settings/src/lib.rs](../../crates/settings/src/lib.rs) と Android [HarmionSettingsTest.kt](../../android/sdk/src/test/java/org/harmion/sdk/HarmionSettingsTest.kt) で、`day-start` の境界前後と `00:00`、`04:30` / `00:00` / `11:59` の受理と `4:00` / `12:00` / `24:00` / `04:60` / 負数の拒否、`Asia/Tokyo` / `UTC` / `America/Los_Angeles` の同一 instant 比較、春の DST ギャップと秋の重複での `logical_date`・次境界待機、決定論的キー単位マージを網羅した。
- 文書: [docs/core/settings.md](../core/settings.md) を追加して [docs/README.md](../README.md) に登録し、[docs/apps/folio/daily-note.md](../apps/folio/daily-note.md) にスキーマと決定論的解決規則を記載した。
- 検証根拠: `cargo fmt --all -- --check`、`cargo clippy -p harmion-settings -p harmion-wiki-core -p mote-core -p mote-hud --all-targets -- -D warnings`、`cargo nextest run --workspace --locked --no-fail-fast -j 4`（2129 passed / 1 skipped）、`nix develop .#android` の `gradle --no-daemon :sdk:testDebugUnitTest`、`perl scripts/check-doc-links.pl`（1048 links / broken 0）が成功した。並列度の高い workspace 実行では既存の timing テスト（`harmion-net-native` の `interpreter timeout_budget_covers_a_blocked_provider_send` など）が単独実行では成功する一方でまれに揺れることを確認した。

### R86 — `harmion-settings` への移行と旧 `folio-settings` 削除（Step 2B）

確認日: 2026-12-31。`wiki-server`・Folio Desktop・Folio Android を `harmion-settings` へ移行し、旧 `folio-settings` の読み書き・自動作成・除外ハック・`wiki.schema = 1` 設定マーカー・`user.*` フォールバックを削除した。

- OAuth grant: `wiki-server connect` の既定 read を `["wiki", "attachment", "harmion-settings"]`、write を `["wiki", "snippet", "attachment", "harmion-settings"]` にし、Android Folio の write を `["wiki", "harmion-settings"]`（read は `all`）にした。
- `wiki-server`: `settings_get` は node 上の全 `harmion-settings` Content を `resolve_settings`（`updated_at` 降順・ID 昇順のキー単位マージ）で解決し、`settings_update` は先頭候補（無ければ `kinds = ["harmion-settings"]` で新規作成）へ変更キーだけを書き、409 は最新候補を再読込して変更キーだけを再適用する（有限回、尽きれば構造化 409 を保持）。設定 Content は wiki の `list`・購読・リンク索引・transclude から分離し、`create_page` / `create_snippet` では `harmion-settings` kind を拒否した。`transclude.rs` の `folio-settings` 除外を削除し、`daily_start_hour`（0〜6 制限）と `daily_date_for_time`、`folio-ffi` の対応 export を削除した。
- Folio Desktop（`apps/wiki-gui`）: `folio_settings.rs` と `folio.rs` を `harmion-settings` の `settings_get` / `settings_update` 経路へ移行し、設定モーダルで `harmion.timezone`（IANA 検証、空欄で端末ローカル）・`harmion.day-start`（`HH:MM` の `00:00`〜`11:59` 検証、空欄で `00:00`）・`folio.daily-template`・`folio.new-page-template`・`folio.home-sort` を編集できるようにした。`today`・`{now}`・`minute_label`・次の境界タイマーを `crates/settings`（`harmion.timezone` + `harmion.day-start`）へ統一した。
- Folio Android（`android/folio`）: `HarmionSettings.kt` の `resolveSettings` / `logicalDate` / `formatLocalNow` を基準に `dailyToday`・`{now}`・日時ラベルを統一し、`FolioSettingsContent.kt` / `FolioSettingsSync.kt` で `harmion-settings` 単独 kind の作成・変更キー更新・409 再読込再適用を実装した。`FolioSettings.kt` に `harmion.timezone` / `harmion.day-start` の編集・検証 UI を追加し、旧 `folio-settings` の購読・自動作成・除外ハック・`user.daily-*` 参照を削除した。
- テスト: Rust の [crates/settings/src/lib.rs](../../crates/settings/src/lib.rs)、[apps/wiki-server/src/store/tests.rs](../../apps/wiki-server/src/store/tests.rs)、[apps/wiki-server/tests/node_attachments.rs](../../apps/wiki-server/tests/node_attachments.rs)、[apps/wiki-gui/src/folio/tests/mod.rs](../../apps/wiki-gui/src/folio/tests/mod.rs) と Android の [HarmionSettingsFolioTest.kt](../../android/folio/src/test/java/org/harmion/folio/HarmionSettingsFolioTest.kt)、[SaveRulesDailyTest.kt](../../android/folio/src/test/java/org/harmion/folio/SaveRulesDailyTest.kt)、[PageChromeTest.kt](../../android/folio/src/test/java/org/harmion/folio/PageChromeTest.kt)、[TemplateTest.kt](../../android/folio/src/test/java/org/harmion/folio/TemplateTest.kt) で、作成・キー単一マージ・409 リトライ・timezone/day-start 反映・wiki 一覧/transclude 非混入を確認した。
- 文書: [docs/core/settings.md](../core/settings.md) にサーバ経路、[docs/apps/folio/design.md](../apps/folio/design.md)・[status.md](../apps/folio/status.md)・[core-boundary.md](../apps/folio/core-boundary.md)・[android-design.md](../apps/folio/android-design.md) を更新した。
- 検証根拠: `cargo fmt --all -- --check`、`cargo clippy -p harmion-wiki-core -p harmion-folio-ffi -p harmion-wiki-server -p harmion-wiki-gui -p harmion-settings --all-targets -- -D warnings`、`cargo nextest run -p harmion-settings -p harmion-wiki-core -p harmion-folio-ffi -p harmion-wiki-server -p harmion-wiki-gui --locked --no-fail-fast`（1202 passed / 1 skipped）、`nix develop .#android` の `gradle --no-daemon :folio:testDebugUnitTest :folio:lintDebug`（381 passed、lint 成功）、`perl scripts/check-doc-links.pl`（1049 links / broken 0）が成功した。
