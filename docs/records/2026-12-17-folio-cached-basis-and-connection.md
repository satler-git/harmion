# Folio Android のキャッシュ・下書き由来の競合と接続停止の調査（2026-12-17）

状態: 記録 / 対象: Folio Android / 最終更新: 2026-12-17
正となる実装: [android/folio](../../android/folio)、[android/sdk](../../android/sdk)

## 症状

1. 1台だけで編集しているのに、Folio がノードに競合を作ることがある。
2. 接続が「接続中」のまま進まないことがあり、最近悪化した。

## 調査

### 実機のデータ

SCG30 の Folio データを確認した。

- `no_backup/subscription-cache` の最新スナップショットは 2026-12-17 22:27 に保存され、ページ `e9b382…` は 22:24 の版 `8de097…` を持っていた。
- `shared_prefs/folio-writes.xml` は 22:28 に更新され、本文指紋 8 件と版 ID 8 件を持っていたが、キャッシュの本文指紋と版 ID はそのどちらにも無かった。起動直後にキャッシュがノードの最新状態より遅れる実例になっている。
- `shared_prefs/org.harmion.sdk.tokens.xml` に `pending_approval` が残っていた。承認フローが途中で切れた後も資格情報が有効で、`isAuthorized()` が false になり承認へ進む経路があったことを示す。

### 競合

ノードは古い編集トークン（basis）からの保存も受理し、その結果を sibling candidate として競合にする。Folio には古いトークンで書く経路が残っていた。

- 下書きの `token` は作成時のままで、保存応答が返った後に新しい下書きへ進んだ場合、下書きファイルの token を更新していなかった。プロセス再起動後の `retryPendingDrafts()` は `draft.token` で送っていた。
- ページ本文が下書きの base のままで、別フィールドの更新などで編集トークンだけが進んだ場合、`pendingDraftFor()` は古い token の下書きを返していた。
- オフラインキャッシュを表示している間（最初の live スナップショット前）に本文を保存すると、キャッシュの古い token をそのまま送っていた。自分の直前の保存や他端末の更新がノードにあると、その保存が競合を作る。接続が遅いほど起きやすい。

### 接続

- `NodeClient.connectionInfo()` はノードサービスが返す `{"ok":false,"error":...}` を確認せず `NodeConnection.fromJson` に渡していた。レート制限や起動直後の未公開が `invalid_connection` になり、`isAuthorized()` は `runCatching { node.connectionInfo() }.getOrNull()` で false と解釈していた。このため保存済み資格情報が有効でも承認フローへ進み、ノードの discovery は UID ごとに 500ms のレート制限があるので、復帰直後などに連続呼び出しがあると起き得た。
- `isAuthorized()` は `ensureRunning()` を同期で呼ぶため、ノード起動が binder 上で長引くと `withTimeout` では打ち切れない。従来の watchdog は承認後・購読前からしか動いておらず、接続中に停止するとスピナーが残った。
- Folio がノードの承認画面へ移ると Activity の `onStop` で ViewModel のジョブがキャンセルされ、承認のポーリングも止まる。戻ったときの `reconnectOnReturn` が `AwaitingApproval` を除外していたため、承認待ちのまま再開されずスピナーが残った。

## 修正

- 本文保存の前に、live スナップショット前ならノードからページを取得して現在の本文とトークンを照合する。同じ本文なら既に保存済み、自分の保存済み本文なら base を進め、別の本文なら競合として送らない（`reconcileFreshBasis`）。本文だけでなくタイトル・プロパティの保存も同じ照合を通す。
- 下書きの base と token を保存 receipt、回収した receipt、下書き再送、ページを開くとき、キャッシュ照合で更新する（`Draft.withBasis`）。`retryPendingDrafts()` はページの現在の token を使う。
- ページ削除、テンプレート種別の変更、埋め込み先の保存、埋め込み先とホストをまとめる一括保存も、live スナップショット前はノードから現在のページを取得して照合してから送る。終了時の最終書き込みは live スナップショットを受け取っているときだけ行い、キャッシュ表示中の未確定の書き込みは下書きとして次回起動時に回収する。
- `NodeClient` はサービスのエラーコードを `HarmionException` として返す。`isAuthorized()` は discovery を `awaitConnection()` で再試行し、一時的な失敗を未認可として扱わない。
- 接続中の時間を接続開始から監視する watchdog を `runSession` の先頭に置き、承認待ちの間は数えない。`reconnectOnReturn` は拒否以外で再接続し、承認待ちから戻ったときに承認を完了させる。

## 確認

- `:sdk:testDebugUnitTest`、`:folio:testDebugUnitTest` 成功。追加テストはキャッシュ編集元の照合4分岐と下書きの編集元更新。
- 実機はデータ確認のみで、修正後の APK のインストールと操作確認はしていない。

## 他の経路の監査

- **タイトル・プロパティ・テンプレート種別・削除・埋め込み保存・終了時 flush** は、live スナップショット前のキャッシュ token を使い得たため、すべて上記の照合か live 条件へ寄せた。
- **デイリーテンプレートのクラスタ同期**は `status == Ready`（live スナップショット後）にだけ動くため、キャッシュ由来の古い token 経路ではない。live 後の購読遅延による通常の同時更新の余地は残る。
- **プロセス終了をまたぐ一括保存（`PendingDocumentBatch`）**は、凍結した要求に作成時の token が入る。別の書き込みが進んだ後に再送すると競合し得る。更新係の確認として残す。
- **Mote** の書き込みは、変更前に毎回 `currentView(id)` でノードから現在の view を取得し、表示中の Capture と本文・属性・token を照合してから送る。削除も照合後に表示済み token を使う。キャッシュ表示中の一覧操作もこの経路を通るため、同じキャッシュ token の競合経路は見つからなかった。

## サブエージェント監査後の追加修正

Folio と SDK／Mote を独立に監査し、残っていた経路を修正した。

- **一括保存**（`PendingDocumentBatch`）: ホスト本文・埋め込み先の base・更新フィールド・試行済みかを保存するようにした。未試行のジャーナルは fresh view で token を組み直してから試行済みにして保存し、試行済みの再開は現在のページが期待する結果と一致するときだけ完了として扱う。一致しない凍結要求は再送せず、下書きへ戻す。旧形式のメタデータが無いジャーナルも再送しない。
- **デイリーテンプレート同期**: `live` のときだけ実行し、`writeMutex` の内側で設定ページを fresh `get` して token を使う。token 失効は fresh `get` で1回やり直す。live スナップショットのマージ後に同期を起動する。
- **結果不明の回収**: 本文だけではなく、タイトル・プロパティ・画像付き保存（同じ request と descriptor の再送）も `unresolvedBodyWrites` で回収する。完了・拒否・トークン再取得の扱いも共通にした。
- **閉じたページの下書き再送**: `live` を条件にし、送信前にノードから fresh `get` して `reconcileFreshBasis` で照合する。`retryOpenDraft` も `live` を条件にした。
- **`overwriteLocal`**: fresh `get` に失敗したら古い token で上書きせず、保存失敗にする。
- **削除**: `live` 前だけでなく毎回 fresh `get` と競合フラグを確認する。
- **埋め込み保存**: ホストと埋め込み先の両方を live 中も fresh `get` して照合する。token 失効の再試行でも照合し直す。`AlreadyStored` でも未登録の画像がある下書きは消さない。
- **live スナップショット**: キャッシュからの最初の live スナップショットでは、古い `WriteLog` があってもノードの版を基準として取り込む。
- **接続**: 承認完了後にステータスを `Connecting` に戻す（承認後の購読停止も watchdog が打ち切る）。承認画面の戻る／閉じるは拒否として確定する。`connect-complete` 後の caller 登録失敗は資格情報を捨てず、登録を再試行して失敗だけ記録する。
- **Mote**: 削除は fresh `get` の token を使う。一括 Wiki 送信は再開時に送信先の作成有無と各ソースを fresh に確認し、未コミットなら fresh token で batch を組み直して保存してから送り、コミット済みなら完了、変更があればソースごとの経路へ戻す。Ready 前の `Loading` は 35 秒、`Approving` は 12 分で打ち切る。

確認: `:folio:testDebugUnitTest` 310件、`:sdk:testDebugUnitTest` 8件、`:mote:testDebugUnitTest` 62件、`:folio:assembleDebug`、`:mote:assembleDebug`、`:app:assembleDebug` 成功。

## 残り

- 実機で「編集 → プロセス終了 → キャッシュ表示中の即時編集 → 再接続」と、承認待ちからの復帰を通していない。
- ノードの discovery レート制限（500ms）自体は変えていない。SDK が同じ経路で discovery を複数回呼ぶため、初回接続に 600ms の待ちが入ることはある。
- 作成応答を失ったページ作成は、再試行で同じページを二重に作らないためのジャーナルを持たない。
- `ensureRunning()` の短い開始スロットルは `node_unavailable` として返り、SDK 側の自動再試行は短い待ち回数に限られる。
