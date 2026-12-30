# Interpreterの現状と検討課題

状態: 記録（Interpreter v1 時点の検討メモ。現行契約ではない）
対象: Interpreterの要件・契約・実装・利用状況の整理と仕様改善の検討材料
最終更新: 2026-12-30
正となる実装: 現行は [Interpreter v2契約](../../contracts/interpreter-v2.md)。以下は v1 当時の参照。

> 2026-12-30: このメモは Interpreter v1 時点の現状と検討課題を保存した履歴である。現行仕様は [interpreter-v2.md](../../contracts/interpreter-v2.md)、実装は B1〜B9b で v2 に移行済み。以下の v1 記述・リンクは当時の検討経緯として残す。
>
> 2026-12-30 追記: W-13 で built-in Provider は `wiki/links` / `wiki/outline` / `wiki/transclude` の3種になった（`wiki/links` は廃止）。全3種は manifest schema で入力を厳格検証し、`wiki/links` は `include` / `limit` と `partial`、時刻非依存の決定論ソートを持つ。Folio GUI は `![provider(args)]` の汎用引数パーサを持ち、不正な args は RPC を送らず静かな `invalid_input` を表示する。

このメモは、Interpreterの現状を一枚に整理し、[architecture.md](architecture.md)・[requirements.md](requirements.md)・[domain.md](domain.md) と併せて仕様改善を相談するための材料である。個々の判断や契約の詳細は各正本を参照する。

> 2026-12-24: 管理 Web・ブラウザ OAuth・OAuth origin の Provider ticket は削除済み。管理操作（Provider 承認・統合接続承認）は所有者専用の管理プレーン（CLI/TUI、Android は in-process JNI）、ローカルアプリのデータ通信は HTTP over UDS（Android のサードパーティ SDK データプレーンだけ pinned loopback HTTPS を暫定維持）を使う。以下の現状記述のうち管理UI・ブラウザticket・loopback HTTPS前提の部分はこの更新で置き換える。

## 1. 要件・設計での位置づけ

- **責務の境界**（[requirements §2](requirements.md#L24-L34)）: HarmionはInterpreterのローカル登録・発見・呼び出し仲介・認可を担う。計算の実装、入力の選択、純粋な計算はアプリ側。Interpreterの利用は任意で、通常のデータアクセスだけを実装するアプリも認める。最初の実証アプリは未確定。
- **権限**（[requirements §6.2](requirements.md#L181-L190)）: `Read<Filter>`、`Write<Filter>`と別に、`Call<Interpreter>`（指定Interpreterの呼び出し。all指定も初期案）と`Provide<Interpreter>`（指定した名前の提供元。複数名を列挙でき、空は全名）がある。どちらもRead/Writeを含意しない。
- **v1の原則**（[requirements §7.1](requirements.md#L226-L237)）:
  - 同一ローカルノード内で登録・発見・呼び出しを仲介し、遠隔ノード上のInterpreterを探して実行する保証は持たない。
  - 承認済みの名前はノード内で一つ。同名の提供元は登録承認時にユーザーが選ぶ。承認と現在の接続・稼働状態は分ける。
  - ProvideとCallは別権限。呼び出しによって提供元にHarmionのデータアクセス権限は付与しない。
  - QueryとInterpreterの組み合わせは呼び出し元アプリが行う。入力は呼び出し元が選んだ版のスナップショットで、提供元がIDから最新値を取り直す契約ではない。
  - 純粋性はアプリ実装が守る契約で、サンドボックスによる強制はしない。未起動なら利用不能を返し、自動起動は後回し。
  - 初回接続はアプリ開始→所有者の管理プレーン承認（CLI/TUI、Android は in-process）→アプリのポーリング完了に統合し、`provide_names`に含まれる名前は追加承認なしでapprovedになる。
- **アーキテクチャ**（[architecture.md](architecture.md#L7)、[§3](architecture.md#L55-L66)、[§4](architecture.md#L68-L101)）: Interpreterはnode内のモジュールで、登録・発見・提供元選択・呼び出し仲介だけを持ち、計算の実装や勝手なContent取得を持たない。提供元は別プロセスまたは別アプリで、App API の WebSocket（ローカルは HTTP over UDS、Android SDK は暫定 pinned loopback HTTPS）上の JSON-RPC 2.0（attach・invoke・cancel）で接続する。ブラウザ提供元と OAuth origin の単回 ticket は削除した。Rustのclient crateはアプリ用SDKとProvider SDK、管理クライアントを持つ。実用化の優先順は復帰同期、大容量・長期運用、OS対応（Linux→Android→Windows）の後で、Interpreterは後回しにされている。Androidは断続接続ノードとして扱う。
- **domainとの接点**（[domain.md](domain.md#L62)、[§3.1](domain.md#L68-L74)）: domainは更新グラフから通常値のスナップショットと固定basisを作る。編集トークンはbasis/frontierを封入する不透明なトークンで、認可・制限・発行はnodeが付ける。v1のInterpreter入力はトークンそのものではなく、nodeがトークンから実体化した通常値だけのスナップショット。提供元にbasis・履歴・競合候補・編集トークンは渡さない。
- **既存の決定**: [roadmap D-8](../roadmap.md#L23)はLedgerの計算をInterpreterに置かず、hledgerライブラリをAndroidアプリにリンクすると決めた。[L-6](../roadmap.md#L182)も計算をアプリが持ち、Interpreterの有無に依存させない。

## 2. 現行v1契約の要点

詳細は[Interpreter v1契約](../../contracts/interpreter-v1.md)、App APIの入口は[app-api.md §5](app-api.md#L239-L262)にある。

- **登録と承認**（[契約 §2](../../contracts/interpreter-v1.md#L21-L57)）: manifestは名前（1〜128バイト、ASCIIの小文字英数字と`. _ - /`）、`contract_version`（v1は1のみ）、入力・出力JSON Schema（各64 KiB以下。ノードは解釈せず宣言として扱う）、任意の`default_query`（`{"kinds":[...]}`だけ。ノードは実行しない）。`provide`を持ち`provide_names`が空でないアプリは、その集合に含まれる名前だけ登録でき、含まれる名前は所有者の追加承認なしでapprovedになる。`provide_names`が空（全名）ならpending。承認済みの同じ名前が別にあると`replace`明示時だけ置換する。登録・承認はSQLiteに永続化し、接続セッション・ticket・入力streamはメモリだけに置く。
- **接続**（[契約 §4.1](../../contracts/interpreter-v1.md#L59-L85)）: 提供元はアプリ資格情報付きで`/provider/v1/connect`にApp APIのWebSocket（ローカルはHTTP over UDS、Android SDKは暫定pinned loopback HTTPS）を開き、`interpreter.attach`する。接続時に登録がapprovedで、所有元アプリが現在`provide`を持つことをDBで再検査する。一つのprovider IDに同時に接続できるセッションは一つで、新しいattachは古いセッションを閉じ、その実行中呼び出しを失敗させる。ノードは20秒ごとにPingを送るが、Pongの期限監視はv1でしない。ブラウザ提供元用の30秒・単回のticketとOAuth originの`/provider/connect`は削除した。Rustの`ProviderClient`は再接続APIを持つが、呼び出しの並列実行ループや失われたinvocationの自動再送は提供しない。
- **呼び出し**（[契約 §4.2](../../contracts/interpreter-v1.md#L87-L128)、[§5.3](../../contracts/interpreter-v1.md#L206-L226)）: `interpreter-call`は`{provider(名前), input, contents:[{id, token}], timeout_ms}`。ノードがトークンからスナップショットを実体化し、呼び出し元の現在のRead権限で可視か検査し、提供元には`contents`（通常値、`conflict`付き）と`input`だけを送る。トークン自体は送らない。提供元はContent IDから最新値を取りに行けず、ノードも暗黙にQuery/Subscribeを実行しない。`timeout_ms`は100〜30,000 ms（省略時10,000）。非ストリーミングのProviderメッセージは2 MiB以下、明示`input`は深さ128・要素合計32,768・128 KiB以下。
- **結果とエラー**（[契約 §4.2](../../contracts/interpreter-v1.md#L113-L128)）: `data`は任意JSONで1 MiB以下、`display`は任意（省略可・null可）でmedia typeと64 KiB以下のテキストを持ち、表示専用で逆変換・編集契約はない。提供元アプリのエラーはHTTP 200の`status:"error"`と`code`/`message`/`details`、プロトコル違反は502 `interpreter_invalid_response`。未接続は503 `interpreter_unavailable`、タイムアウトは504 `interpreter_timeout`、キャンセルは409、同時実行超過は429。
- **大きな入力**（[契約 §4.3](../../contracts/interpreter-v1.md#L130-L168)、[§5.4](../../contracts/interpreter-v1.md#L228-L236)）: 入力が2 MiBを超え得る場合は`interpreter-call-stream`で`start`/`chunk`/`end`/`cancel`を1要求ずつ送る。アップロードは60秒以内、論理上限は128 MiB。ノードは同じWebSocketで`interpreter.invoke`（`stream`記述子）→`interpreter.invoke.chunk`→`interpreter.invoke.end`を送り、提供元は完了まで内容を蓄積してから結果を返す。**出力のストリーミング・部分応答はない。**
- **キャンセルと冪等性**（[契約 §4.4](../../contracts/interpreter-v1.md#L170-L178)、[§5.5](../../contracts/interpreter-v1.md#L238-L244)）: 呼び出しを開始したアプリだけが`interpreter-cancel`できる。ノードは提供元へ通知し待機を終了するが、純粋性・即時停止は提供元実装の契約で強制しない。呼び出しは冪等ではなく、request receiptもない。同時実行上限はノード全体32件・アプリごと8件・提供元ごと8件。入力streamは全体32件・アプリごと8件。
- **発見・統合接続**（[契約 §5.1](../../contracts/interpreter-v1.md#L190-L194)、[§6](../../contracts/interpreter-v1.md#L246-L307)）: `interpreter-list`/`interpreter-describe`は承認済み提供元（自分の未承認登録や管理者には追加情報）を返す。`connected`は現在のプロセス内セッションだけを表す。初回接続は`connect-start`→所有者の管理プレーン `connect-list`/`connect-approve`→`connect-status`/`connect-complete` に統合され、OAuthクライアント作成・grant確定・Provider登録/承認を一つのtransactionで行う。ブラウザOAuth origin、ヘルパーページ、`POST /connect/ticket` は削除した。
- **v1の範囲外**（[契約 §7](../../contracts/interpreter-v1.md#L336)）: 遠隔Interpreter、自動起動、出力のストリーミング/部分応答、実行サンドボックス、提供元ごとのgrant・quota・監査、入力Contentのストリーム取得、表示の逆変換、管理UIからの呼び出し補助。

## 3. 実装・利用の現状（2026-12-20時点）

- **nativeはv1のローカル初期スライスが実装済み。** 契約の型と検証、node の登録・承認・セッション・呼び出し、net-native の App API（HTTP over UDS、Android SDK は暫定 pinned loopback HTTPS）・Provider WebSocket、Rust SDK・CLI・管理プレーンの一覧/定義表示/承認・TUI の接続承認画面が入っている（ブラウザ OAuth origin・OAuth ticket・管理 Web は削除）（[R52](../records/implementation-review.md#L451)、[R53](../records/implementation-review.md#L461)、[R54](../records/implementation-review.md#L472)、[R55](../records/implementation-review.md#L480)、[R64](../records/implementation-review.md#L576)、[R74](../records/implementation-review.md#L690)）。ストリーミング入力の実装とテストもある（[interpreter_stream.rs](../../crates/net-native/tests/interpreter_stream.rs)）。
- **実行できる範囲は限られる。** Worker/DOはInterpreterと統合接続を提供せず、App APIはfail closed（[R52の限界](../records/implementation-review.md#L459)）。Androidの提供元常駐・実行方式は未検証と明記されている（[requirements §7.3](requirements.md#L260)）。
- **提供元の実装は少ない。** リポジトリ内で実際に登録・接続する提供元は、wiki-serverの`wiki/links`、`wiki/outline`、`wiki/transclude`の3つ（[provider.rs](../../apps/wiki-server/src/provider.rs#L19)、[provider_loop.rs](../../apps/wiki-server/src/provider_loop.rs)）。提供元を書くための公式SDKはRustの`ProviderClient`だけで、WebやAndroid向けのProvider SDKはこのリポジトリにない。
- **呼び出し元も限られる。** 通常アプリがnodeの`interpreter-call`を呼ぶ実装はリポジトリ内に見当たらず、CLIの`interpreter-call`（`--app-token-file`で通常のアプリ資格情報を渡す）とテストが主。wiki-guiの埋め込み表示はwiki-serverのローカルInterpreter v2橋渡しを使い、非node構成では旧`provider_call`へフォールバックする（[wiki-gui](../../apps/wiki-gui/src/source.rs)、[CLI](../../apps/cli/src/main.rs#L349)）。
- **利用を後押しする決定がない。** D-8でLedgerの計算はInterpreterから外れ、要件上もInterpreterは任意で、最初の実証アプリは未確定。アーキテクチャの優先順でもInterpreterは後回し。仕組みはあるが、最初の具体的な利用アプリと用途が決まっていない。

## 4. 文書と実装のずれ・未決事項

- **同名再登録時の承認状態。** [契約 §2](../../contracts/interpreter-v1.md#L40)は「同じアプリが同じ名前を再登録すると、`provider_id`と承認状態を保ったままmanifestを更新する」と読める。実装（[registry.rs](../../crates/node/src/interpreter/registry.rs#L68-L85)）は、manifestが変わり、かつその名前が`provide_names`に列挙された事前承認でなければ、approvedをpendingに戻す（[R64](../records/implementation-review.md#L584)）。どちらを正とするか未決。
- **Content件数の上限（解決済み）。** 実装は[`MAX_CALL_CONTENTS = 256`](../../crates/protocol/src/interpreter.rs#L24)を持ち、非ストリーミングは413で拒否する。2026-12-21 に契約・文書を実装に合わせ、[契約 §4.2](../../contracts/interpreter-v1.md#L109)・[§5.3](../../contracts/interpreter-v1.md#L219)、[requirements](requirements.md#L246)、[app-api](app-api.md#L259) を256とした。256は敵対的レビュー H-05 の増幅緩和である（[監査記録](../records/2026-12-21-code-audit.md)）。
- **`Call<Interpreter>`の粒度。** [requirements §6.2](requirements.md#L187)は「指定Interpreterの呼び出し。all指定も初期案」と書くが、[契約 §1](../../contracts/interpreter-v1.md#L9-L17)のgrantは真偽値の`call`で、呼び出せる提供元の名前集合を持たない（`provide_names`に相当する`call_names`がない）。実装もbooleanの`call`。要件の文言を直すか、提供元単位のCall権限を契約に入れるかが未決。
- **ストリーミング入力の台帳記録。** 契約・実装・テストにはストリーミング入力があるが、[implementation-review](../records/implementation-review.md)のR52〜R55にはストリーミング入力を追加した記録が見当たらない。台帳との対応を確認する必要がある。

## 5. 検討課題

### 5.1 提供元の供給

- **未起動なら使えない。** 提供元は別プロセス/別アプリで、自分から接続している間だけ利用可能。ノードが提供元を起動するAPIはなく、自動起動はv1の範囲外。未接続は503になる。Androidではバックグラウンドプロセスが落ちやすく、常に使える計算手段になりにくい。
- **実装・常駐の負担が大きい。** attach・invoke・chunk・cancel・再接続、App API のトランスポート（ローカルは HTTP over UDS、Android SDK は暫定 pinned loopback HTTPS）を提供元側が守る必要がある。ブラウザ OAuth origin と ticket は削除済み。公式 SDK が Rust の `ProviderClient` だけでは、Web や Android のアプリ作者が提供元を出しにくい。Android の常駐・実行方式自体も未検証。
- **名前と承認の運用が重い。** 名前は全アプリ共通のフラットな空間で、承認済みの同名提供元は一つ。置換は所有者の明示操作が要る。アプリ単位の名前空間や、提供元の登録解除・個別承認取消しのAPIも見当たらない。
- **提供元がデータを取得できない。** 提供元はRead権限を持たず、ノードが代わりにQuery/Subscribeせず、`default_query`も宣言だけで実行されない。呼び出し元が全Contentを選んで渡すため、提供元はデータ選択を内包できず、呼び出し元は同じ選択ロジックを毎回実装する必要がある。
- **返せる結果が小さい。** `data`は1 MiB、`display.text`は64 KiBで出力ストリーミングもない。入力は128 MiBまで送れるという非対称があり、大きな一覧や集計結果を返す用途は成立しにくい。
- **ローカルノード限定。** 遠隔Interpreterは範囲外で、スマートフォンから自宅PC等の提供元を使えない。

### 5.2 利用側の価値と使い勝手

- **任意機能で、最初の用途がない。** 要件自身がInterpreterの利用を任意とし、D-8でLedger計算をアプリ内に持つと決めている。提供元がなくてもアプリは成立するため、アプリ作者が外部プロセスへの依存を選ぶ理由が弱い。
- **入力の準備が編集ワークフローと結びつく。** 計算のために`get`/`query`で編集トークンを取り、`interpreter-call`へ渡す必要がある。トークンは回収されると`token_expired`になり、表示・計算専用の安定したスナップショット参照やハンドルはない。
- **発見と可用性が受動的。** 呼び出し元ができるのは`interpreter-list`/`interpreter-describe`のポーリングだけ。提供元の追加・接続状態の変更通知はない。未導入・未承認・未起動の区別や、ユーザーにどのアプリを起動/導入すればよいかを示す情報もない。
- **結果の再利用性が低い。** 結果は任意JSONとテキストの`display`だけで、構造化表示・操作・共通UIの契約はない。呼び出し元が結果の解釈と表示を実装する必要がある。
- **失敗時にアプリがローカル計算へ戻る。** 提供元未起動、再接続、ノード再起動などで503になり、呼び出しの自動再送や待ち行列もない。依存してよい機能と感じられにくい。

### 5.3 権限・信頼・プライバシー

- **`call`が全提供元一括。** 承認済みのどの提供元でも呼べ、提供元名ごとの呼び出し許可や呼び出し単位の同意がない。回数・課金・監査もv1の範囲外。要件の`Call<Interpreter>`の「指定Interpreter」と契約のboolean `call`のずれは§4の通り。
- **提供元の同一性が呼び出しに固定されない。** `interpreter-call`の宛先は名前だけで、結果にも実際に計算した提供元IDが含まれない。所有者が同名の別提供元へ置換すると、既存の呼び出し元は知らないまま別アプリへ計算を依頼することになる。
- **マニフェスト変更と承認の関係。** §4のとおり、承認後にmanifestが変わった場合の扱いが文書と実装で異なる。承認済み提供元が入出力契約を事後変更できるかは、呼び出し元の信頼に直結する。
- **データ共有の同意・監査がない。** 呼び出し元が読めるContentなら、どの提供元にも渡せる。提供元にRead権限は付与されないが、渡されたスナップショットは読める。「純粋な計算」は契約上の約束で、サンドボックス・監査・提供元ごとのデータ範囲制限はない。提供元は別アプリなので、ネットワーク送信を含め実装を強制できない。
- **`display`のmedia typeが自由。** 形式は`type/subtype`と`+ - . _`だけの制限なので、`text/html`や`image/svg+xml`も通る。呼び出し元がWebView等で描画した場合の安全性（許可するmedia typeやエスケープ）が契約にない。
- **名前の所有となりすまし。** 名前はアプリに紐づかない。`provide`と`provide_names`空（全名）を持つアプリは任意の名前をpendingで登録できる。呼び出し元は名前で呼ぶため、正規の提供元が不在の間に同名の別提供元が承認されると、その名前の計算が別アプリへ渡る。
- **ブラウザ提供元のOriginとセッション寿命が読みにくい。** §1はブラウザOrigin付き接続を拒否するとしつつ、ブラウザ提供元はOAuth originのticket経路で許可する。どの境界でどのOriginを許すのか明示が必要。access tokenは10分だが、確立済みの提供元セッションがtoken期限切れで切れるのか、grant失効まで続くのかも明記されていない。

### 5.4 可用性・プロトコル

- **提供元IDごとに一セッション。** 新しいattachが旧セッションを閉じ、旧セッションの実行中呼び出しは失敗する。提供元アプリの再起動や二重起動が呼び出し失敗になる。呼び出しは冪等でなくreceiptもないので、自動再送できない。
- **半切断を検出しない。** 20秒ごとのPingはあるがPongの期限監視をしないため、接続が`connected`に見えたまま呼び出しだけがタイムアウトする状態を作れる。
- **並列呼び出しの責任が曖昧。** ノードは提供元ごとに8件までの同時呼び出しを許すが、Rustの`ProviderClient`は1接続を順に扱うAPIで、提供元が同じ接続上で複数invokeを多重化すべきか、順に処理してよいかが契約上明瞭でない。遅い呼び出しが後続を詰まらせる可能性がある。
- **容量制御が即時拒否だけ。** 同時実行上限超過は即429で、待ち行列や`Retry-After`がない。最大タイムアウトは30秒で、長い計算の扱いもない。
- **ノード再起動でセッション・ticket・streamが消える。** 提供元の再接続はアプリ側の責務で、ノードは呼び出しを保持・再送しない。ブラウザ提供元はaccess tokenが残っていないとticketを再取得できない。Worker/DOとAndroidの提供元は現状の実行経路が限定的/未検証。

### 5.5 契約の明確さ・相互運用

- **スキーマが宣言だけで検証されない。** `input_schema`/`output_schema`はノードが解釈しないため、誤った入力が提供元まで届く。型・必須項目は呼び出し元と提供元が別途合意する必要があり、汎用UIや自動検証を作りにくい。
- **数値の10進表記保持と「符号化後バイト数」の定義が実装依存。** JSON数値の字句を保持する要求は一般的なJSONパーサと相性が悪い。暗黙入力の深さ・要素数や、上限判定に使う符号化・正規化の方法も契約上明確でない。
- **ID表現とエラーコードの記載漏れ。** provider IDは「32バイトのprovider ID」と書かれつつ例は`"hex"`で、生バイトかhex文字列か読みにくい。本文に出る`interpreter_not_approved`が契約のエラー表に見当たらないほか、実装の`stream_contents_limit_exceeded`も表にない。
- **ストリーミング入力途中のトークン失効が未定義。** chunk受理後に`end`でContentを実体化するため、その間にトークンが回収されたりRead権限が縮小されたりした場合の結果が明記されていない。
- **提供元の説明情報がない。** manifestは名前・契約バージョン・スキーマ・デフォルトQueryだけで、人間向けの説明・例・作者・アイコンの類がない。呼び出し元アプリが提供元の用途を人に見せる手段が乏しい。
- **一覧の更新通知がない。** 提供元の追加・承認・接続状態の変化を購読する仕組みがなく、呼び出し元はポーリングする必要がある。

## 6. 相談したい論点

1. **Interpreterを何のために残すか。** 最初の実利用アプリと具体的用途は何か。D-8の「アプリが計算を持つ」方針と両立する価値はどこにあるか。
2. **提供元にHarmionのデータを読ませるか。** 呼び出し元が選んだスナップショットだけを渡す現行原則を維持するか、Query委譲や読み取り専用の委任scopeを別権限として考えるか。domainのbasis・編集トークンとどう接続するか。
3. **Callの認可単位と提供元の信頼。** アプリ単位の一括許可のままでよいか、提供元単位・呼び出し単位に分けるか。名前ではなくprovider IDで固定するか。manifest更新・置換・承認取消しをどう扱うか。データ共有の同意・監査を入れるか。
4. **提供元のライフサイクルをノードがどこまで担うか。** 自動起動、待ち行列、呼び出しの再送・再開、並列性、Androidでの常駐をどうするか。提供元アプリが自分で起動・再接続する現行モデルを維持するか。
5. **入出力契約を見直すか。** Content件数上限をどう確定するか。出力の大きさ・ストリーミング、表示の構造化、スキーマ検証、数値・バイト長の正規化をv1で扱うか、次の契約版に送るか。
6. **文書と実装のずれをどちらに合わせるか。** §4の3点と台帳の記録を確定し、v1契約を改訂するか、契約バージョンを上げるか。
7. **v1の範囲外のうち次に取り組むものは何か。** 遠隔Interpreter、監査・quota、サンドボックス、出力ストリーミング、Android・Worker対応の優先順をどうするか。

## 7. 参照

- 要件: [requirements.md](requirements.md)（§2、§6.2、§7）
- 構成: [architecture.md](architecture.md)（実用化の優先順、§2〜§4）
- 内部表現: [domain.md](domain.md)（スナップショット、basis、編集トークン）
- 契約: [interpreter-v1.md](../../contracts/interpreter-v1.md)、[app-api.md](app-api.md)（§5）
- 計画: [roadmap.md](../roadmap.md)（D-8、L-6）
- 実装記録: [implementation-review.md](../records/implementation-review.md)（R52〜R55、R64、R74）
