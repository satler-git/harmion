# Folio Android の操作と表示の一貫性

状態: 記録
対象: Folio Android と、テスト中に見つかった Harmion Android・Mote Android の挙動
最終更新: 2026-12-02
正となる実装: [Folio](../../android/folio)・[Harmion Android](../../android/app)・[Mote](../../android/mote)

Folio を開く、探す、書く、戻る流れで、同じ見た目の操作が同じ結果になるか、同じ内容が表示状態をまたいでも同じように読めるかを調べる。起点は利用者の実機メモ。12月1日の指摘と修正履歴は [UX レビュー](2026-12-01-folio-android-ux-review.md) と [変更レビュー](2026-12-01-folio-android-change-review.md) を参照する。

現行のソースを照合した。エミュレータで起動した Folio は 11 月 30 日に入れた開発版だったため、現行ビルドでの画面再現は各項目の確認に残す。

## Folio Android で見つかったこと

### 編集の入口とフォーカス

- [ ] **空の埋め込みに書き始められない。** 既存の空ページを `![[ページ]]` で取り込み、本文とヘッダーの編集操作をそれぞれ試す。コード上は本文の空・非空にかかわらず、対象の解決、編集トークン、深さなどで編集メニューの可否が決まる。空の既存ページ、未作成の参照先、編集不可の参照先を分けて再現する。関連作業は W-9。[埋め込みの描画](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L353)
- [ ] **タイトル編集で視線が飛ぶ。** タイトルをタップするとダイアログが開く。見えているタイトルをその場で編集する案を試し、本文との間のフォーカス移動と IME の確定を確認する。[タイトルのタップ](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2099)
- [ ] **メニューを開いても IME が残る。** 本文入力中にナビゲーションドロワー、ページの「⋯」、埋め込みの「⋯」をそれぞれ開く。開いた時に IME を閉じる案と、メニューを閉じた後のカーソル・選択範囲の扱いを検証する。ドロワーとページメニューの入口に明示的な IME 非表示処理はない。[ドロワー](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L304)・[ページメニュー](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1930)
- [ ] **ツールバーの「上」「下」の対象が分かりにくい。** 実装上はカーソル位置のアウトライン項目を同階層で移動する操作。親子項目のあるリスト、通常段落、先頭・末尾で押せる条件と移動範囲を確認する。[操作の有効条件](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1661)・[移動処理](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1784)

### 同じ本文の見え方と操作

- [ ] **引用ブロックの行間が広い。** 連続する引用行、空行を挟む引用、自動折り返しのある引用を、編集時と取り込み表示時で比べる。同一引用ブロック内の行間と、ブロック間の余白を別々に見る。
- [ ] **箇条書きの階層が見分けにくい。** 3階層の箇条書きに折り返し行を含め、親子関係が一目で分かるか確認する。インデント幅と縦ガイド線が候補。
- [ ] **本文の1行目だけ高さが小さく見える。** 文書先頭と途中に同じ段落・見出しを置き、文字サイズ設定ごとに比較する。見出し以外にも出るかと、文字の高さ・行送り・上下余白のどれに差があるかを確認する。
- [ ] **コードブロック全体を消す操作が見つからず、フォーカスの有無で行番号がずれる。** コード専用の削除導線を確認する。編集時の `CodeEditor` と上に重なる非編集中の `CodeView` は、フェンス分の余白と行番号を別の方法で描く。長い行、空行、末尾改行を含むブロックで切り替えを確認する。[編集と表示の切替](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2200)・[非編集中の行番号](../../android/folio/src/main/java/org/harmion/folio/CodeBlock.kt#L149)
- [ ] **フェンスがコードブロックに変わるまで間がある。** インライン再解析には現行コードで 1,200 ms の待ちがある。フェンス入力の確定直後、貼り付け、IME 変換中を比較し、即応性とカーソル・変換の維持を確認する。[再解析の待ち](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1764)
- [ ] **「取り込みを解除」で参照自体が消える。** 現行処理は埋め込み範囲を削除する。ページ取り込みは `![[ページ#節]]` → `[[ページ#節]]` とし、参照先・節・表示名を残す案。通常リンクに対応する表現がない種類の扱いは要検討。[解除処理](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1771)

### 接続と設定

- [ ] **他アプリから戻ると短時間で「接続できません」が出てちらつく。** Folio の前面・背面切替、画面ロック、ノード再起動を分け、ノードの稼働状態、購読の再開、Folio の表示が変わる時刻を突き合わせる。キャッシュで読み続けられる場合と読めない場合も比較する。ノードの停止、購読再接続、表示上の過渡状態のどれが起点かは要確認。[接続セッション](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L199)
- [ ] **設定の「ノードの状態」が正常時に押しても反応しないように見える。** コード上は正常時にも押せる行で、遷移先の「同期の状態」は状態表示だけになる。押した瞬間に遷移しないのか、遷移後に次の操作がないのかを区別し、タップの手掛かりと遷移先で得られる情報を確認する。[設定行](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L3151)・[同期画面](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L600)

## 実装から追加した Folio の確認候補

- [ ] **戻ったときに元の位置から再開できるか。** 検索・全ページ一覧へ戻る経路は実装済み。長い検索結果や一覧の途中からページを開き、さらにリンクを辿り、戻るボタンとシステムの戻る操作で、検索語・スクロール位置・元のページが復元されるか確認する。[遷移元の復元](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L1616)
- [ ] **ドロワーの位置と開き方が画面をまたいで変わる。** ホームでは右側にメニューがあり、ページでは左側の戻るボタンの隣にある。ページ内の端スワイプはテキスト選択との競合を避けるため無効。ホーム・一覧・ページを往復し、同じ用事の操作が毎回同じ場所で見つかるか比較する。[ページのドロワー](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L252)・[ホームの上部バー](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L631)・[ページの上部バー](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1881)
- [ ] **同じ接続状態でも画面で文言と見え方が変わる。** キャッシュを持つ接続失敗時、ホーム・一覧の共通表示はオフラインと判定する。エディターの失敗帯は接続失敗の文言を使う。同じ切断をホーム・ページ・設定で見比べ、閲覧・編集・再試行への影響が読み取れるか確認する。[キャッシュありの表示](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L661)・[エディターの失敗帯](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2022)
- [ ] **同名ページへの参照で次の操作が揃っていない。** 取り込みは同名が複数あることを表示する。本文のリンクは解決できない場合に作成処理を呼ぶ。すでに同名ページが2件ある状態で両方をタップし、選択・新規作成の扱いを確認する。[取り込みの未解決表示](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L379)・[本文リンク](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2183)

## Harmion Android

- [ ] **競合解決で「操作を完了できませんでした」。** Folio から開いた場合とノードアプリ内から開いた場合を比較し、候補の採用・本文マージ・削除競合のどの経路で出るかと、返されたエラーコードを確認する。この文言は競合画面の汎用エラー。関連作業は C-11、導線の決定は D-42。[競合エラーの文言](../../android/app/src/main/java/org/harmion/android/ui/ConflictModels.kt#L314)・[書き込み失敗時の処理](../../android/app/src/main/java/org/harmion/android/ui/ConflictsViewModel.kt#L525)

## Mote Android

- [ ] **返信の上下の余白が大きい。** 返信の引用プレビューには最低 44 dp の高さがある。タイムライン上の返信、詳細、入力欄の返信先表示のどれが気になるかを確認し、通常投稿と比べる。本文との距離を詰める場合は返信元へ移動するタップ領域も確認する。[返信の引用プレビュー](../../android/mote/src/main/java/org/harmion/mote/MoteScreen.kt#L1916)
- [ ] **最下部にいる状態で投稿しても、新しい投稿まで追従しない。** 現行の追従条件は新着 ID を受け取った時点で先頭インデックス 0・オフセット 0・スクロール停止中。送信直前は最下部でも、IME やリスト更新後に条件を外すか確認する。過去ログを読んでいるときと返信元ジャンプ中は、その位置を保てるかも確認する。[最下部への追従処理](../../android/mote/src/main/java/org/harmion/mote/MoteScreen.kt#L1513)
