# Folio Desktop の Elyx モック比較とデザイン寄せ（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)

## 1. 概要

Folio Desktop の新シェル（`--folio-shell`）と Elyx モック（[mockups/folio-desktop](../../mockups/folio-desktop)）を画面ごとに比較し、デザイン寄せの修正を 8abbd21（マージ 00e86a3）で入れた。本記録は比較結果、修正内容、残った差分とその理由、モック間の不整合に対する正本判断を残す。判断の正本は [design.md](../apps/folio/design.md)、実装状況は [status.md](../apps/folio/status.md) §3。

## 2. 8abbd21 の修正

- 同名リンク選択ダイアログを `dialogs.elyx` に寄せた。560px、padding 20、gap 16、ヘッダ「同名のページがあります」＋閉じる、ページ名 19 SemiBold、候補カード radius 8 / padding 12、選択行 `surface-hover` ＋ `accent` 1.5px 枠。本文3行プレビューは snippet/code を等幅 12px、ページ散文を IBM Plex Sans JP 12px、空ページは「（空のページ）」。既存の「今後もこのページを開く」チェックは維持した。
- 本文タイポグラフィを揃えた。上余白 56px（タイトル y≈100）、本文 15px / 行高 1.75、見出し h1=24 / h2=19 / h3=16。タイトル入力欄は 30px を維持。
- snippet 埋め込みを揃えた。キャップ高さ 30、`code-bg`、タイトルなし、言語ラベルは `text-muted` の等幅 11px、右にコピーと `⋯`（開くボタンなし）、下端の閉じ線なし、本文は行番号付き（プレビューは複数桁対応の右揃え、編集は gutter）。
- 埋め込みのフォーカス表示を足した。編集可能な埋め込み（表セルを含む子孫）にフォーカスすると、キャップに `accent` 1.5px 枠、`Esc` キーチップ、`accent-quiet` の完了チェックを出す。メニューに「編集」を追加し、選ぶとメニューを閉じてフォーカスする。埋め込みメニューから「参照をコピー」を削除した（Interpreter は維持）。
- 幅広画像のブレイクアウトを足した。intrinsic width が 800px を超える画像を最大 80px/側まで広げ、狭い窓では縮小する。
- 日付オーバーレイの色を開閉で切り替えた。閉じている間は `surface` / `text-faint` / `text-muted`、カレンダーを開いている間は `surface-raised` / `accent` / `text`。
- 細部を揃えた。解決済みリンクは `accent`・下線なし、未作成リンクは `missing` 色＋下線（AntiWebUI の `LineLook` は bool underline のみで破線不可のため実線で代替）。表セルは 13px `text-muted`（フォーカス中は `text`）、ヘッダは SemiBold。inspector は幅 520px、削除アクションはゴミ箱アイコン＋「ページを削除」。接続点は right 26 / top 19、上端帯は px 16 / gap 8、タブは高さ 28 / radius 7。

## 3. 画面ごとの比較

| 画面（モック） | 一致した点 | 残った差分と理由 |
|---|---|---|
| `editor.elyx` | 常設クロームなし、800px 本文、44px 上端予約、タイトル 30px、上余白 56px、本文 15px / 1.75、見出し h1–h3、表セル 13px `text-muted`、リンク色、コードブロック、接続点、上端帯、タブ寸法、幅広画像ブレイクアウト、箇条書きガター/折りたたみ・タスクリスト・インデントガイド（b2c20c9 で追加） | 箇条書きガター/折りたたみ・タスクリスト・インデントガイドは実装済み（制限付き: 折り返し行は最初の視覚行のみ、PageUp/PageDown は隠れ行をスキップしない、Code/Table/Embed を子に含む項目は fold 不可、埋め込み内は fold なし、ヒットエリア 16/18px、省略記号は非編集ウィジェット。詳細は[記録](2026-12-22-folio-desktop-list-controls.md)）。フォントは Regular 1ウェイトのみで SemiBold は合成。 |
| `embed.elyx` | キャップ・下端の閉じ線・深さ1–4、snippet キャップ高さ 30・言語ラベル・行番号・コピー＋`⋯`、フォーカス枠と完了チェック、メニュー「編集」「ページで開く」「リンク解除」 | 「リンク解除」は実装済み（単純解除、2択確認なし。ページ埋め込みは `!` 外し、それ以外は行削除。詳細は[記録](2026-12-22-folio-desktop-unlink.md)）。フラグメント付き・深さ3・深さ4以上のリンクフォールバック・プレビュー内のネスト埋め込み・未解決 Interpreter・未接続／エラーは解除不可。フォーカス時の `Ctrl+E` キーヒントはキー処理を配線しないヒントは誤誘導になるため非表示。snippet のシンタックスハイライトなし。入れ子キャップは 40px。埋め込み本文色はモック間で不一致（下記）。 |
| `attachments.elyx` | インライン画像、クリックで全画面ライトボックス、ホバー時のファイル名、未到着表示、ドラッグ＆ドロップ挿入、幅広画像のブレイクアウト | `Ctrl+V` の画像不可（AntiWebUI のクリップボードがテキストのみ）。生 `image/*` MIME ドロップ未配線。SVG の width/height なし。node backend 添付未対応。添付キャッシュはメモリのみ。ドロップ中オーバーレイ「離すと挿入」なし（AntiWebUI に外部ドラッグ中の状態通知が無い）。ライトボックスの Esc キーチップなし。スクリム濃度差。 |
| `home.elyx` | 一時タブ、6列カードグリッド、タイトル・抜粋・空ページ、並び替え3ボタン、ヘッダのアイコン | カードサムネイル未設定（`Summary` からページ→画像の対応が取れない）。カードのフェードは `home.elyx` と `links.elyx` で値が異なるため `links` 側に統一。 |
| `links.elyx` | 本文下の6列グリッド、直リンクとバックリンクのフラット混在、2-hop アンカー、折り返し、重複排除、クッション、区切り線 | カードのフェードは上記のとおり `links` を正とした。 |
| `palette.elyx` | 680px 中央パネル、1本のリスト、Frecency、日付デイリー行、作成行、設定、見出しジャンプ、修飾クリック | 空入力は先頭20件に上限（Frecency 順）。今日のページが上位一覧にあるときは末尾のデイリー行を隠す（重複回避。性能のため）。スクリムは全画面のまま（モックは top 44px から）。スクリム濃度差。 |
| `calendar.elyx` | 340x362、月表示、前月／翌月・今日、6x7、印、キー操作、日付クリック、開閉の色切替 | スクリムは全画面のまま（安全上の理由）。スクリム濃度差。 |
| `interpreter.elyx` | 静かな枠、キャップの provider 名と種別、`partial` の「一部」、エラー／未接続の静かな1行、再実行とメニュー（参照をコピー） | loading / timeout / stale / 取得時刻なし。ローカル provider のみ。同期 RPC のため更新ごとに同期呼び出し。 |
| `inspector.elyx` | 幅 520px、読み取り専用のメタ情報、削除アクション（ゴミ箱＋「ページを削除」） | `user.*` プロパティは workspace RPC に露出が無く省略。種類は内部値。埋め込み内から開いてもホストの情報。 |
| `dialogs.elyx` | 同名リンク選択の寸法・プレビュー・選択行・チェック、削除確認 420px の文言と配置 | なし（チェック文言は design を正とした。下記）。 |
| `selection.elyx` | auto-surround の記号入力と1回の undo | IME の確定経路を通った記号は文字として入る。 |
| `shell-a.elyx` | — | D-51 で不採用の比較案であり、実装が一致しないのは正しい。 |

## 4. 残差分と理由（Elyx 比較の残り）

- 埋め込みの「リンク解除」は実装済み（単純解除、2択確認なし。2026-12-22、マージ 8b9bc31・実装 22c01de）。ページ埋め込みは `!` を外してリンクに戻し、それ以外は行を削除する。フラグメント付き・深さ3・深さ4以上のリンクフォールバック・読み取り専用プレビュー内のネスト埋め込み・未解決 Interpreter・未接続／エラーは解除不可。埋め込みメニューは「編集」「ページで開く」「リンク解除」（Interpreter は「参照をコピー」を維持）。
- 埋め込みフォーカス時の `Ctrl+E` キーヒントは未実装。キー処理を配線しないヒントは誤誘導になるため表示しない。
- 未作成リンクの破線下線は、AntiWebUI の `LineLook` が bool underline のみで破線を持たないため実線下線で代替。
- 箇条書きガター/折りたたみ・タスクリスト・インデントガイドは b2c20c9（マージ 313cfbf）で実装済み（制限付き）。タスクリストは FR-32 Should、箇条書き fold は design の W-11 完了条件に明記なし。残制限は[記録](2026-12-22-folio-desktop-list-controls.md)を参照。
- パレット/カレンダーのスクリムは、モーダル中に背面の top bar を操作させない安全上の理由で全画面のまま（モックは top 44px から）。スクリム濃度もモックと差。
- パレット空入力は先頭20件に上限（Frecency 順）。今日のページが上位一覧にあるときは末尾のデイリー行を隠す（重複回避）。design 本文／モックは常時末尾。理由は性能と重複回避。
- デイリーの属性／テンプレートは暫定、設定コマンドは暫定（既存記載）。
- カードサムネイル未設定（`Summary` からページ→画像の対応が取れない）。カードのフェードは `home.elyx` と `links.elyx` で値が異なるため `links` 側に統一。
- ドロップ中オーバーレイ「離すと挿入」なし（AntiWebUI に外部ドラッグ中の状態通知が無い）。ライトボックスの Esc キーチップなし。スクリム濃度差。
- `Ctrl+V` 画像不可（AntiWebUI のクリップボードがテキストのみ）。生 `image/*` MIME ドロップ未配線、SVG の width/height なし、node backend 添付未対応、添付キャッシュはメモリのみ。幅広画像のブレイクアウトは実装済み（8abbd21）。
- フォントは Regular 1ウェイトのみ（SemiBold 合成）。
- 埋め込みの入れ子キャップ高さ 40px、snippet のシンタックスハイライトなし。
- Interpreter の loading/timeout/stale/取得時刻なし、ローカル provider のみ。
- W-12 複数ウィンドウ／`ViewState`（`Shift`＋クリックの新規ウィンドウ、`Ctrl+Shift+T`、`ViewState` 分離、Undo 帰属）と W-4 購読は別項目で未着手。

## 5. モック間の不整合と正本判断

- 埋め込み本文色: `embed.elyx` は `surface`、`editor.elyx` と design は `code-bg`。design の `code-bg` を正とした。
- カードフェード: `home.elyx` と `links.elyx` で値が異なるため `links` 側に統一した。
- 日付オーバーレイ色: `editor.elyx` は `surface` 系、`calendar.elyx` は `surface-raised` 系。閉じている間 `surface` / `text-faint` / `text-muted`、開いている間 `surface-raised` / `accent` / `text` と開閉で切り替える。
- 同名リンクのチェック文言: モックは「常に」、design は「今後もこのページを開く」。design を正とした。
- `shell-a.elyx` は D-51 で不採用の比較案。実装が一致しないのは正しい。

## 6. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server -p harmion-wiki-core --locked` は 440 passed / 1 skipped（gui 260、server 80、core 100）。追記: 箇条書きガター等の追加後は 468 passed / 1 skipped（gui 277、server 80、core 111）。追記: リンク解除の追加後は 475 passed / 1 skipped（gui 284、server 80、core 111）。
- `perl scripts/check-doc-links.pl` でリンク切れが無いことを確認した。

## 7. 参照

- 実装状況: [status.md](../apps/folio/status.md) §3
- 設計: [design.md](../apps/folio/design.md) §4・§5.1・§5.3・§5.4・§9・§10
- 計画と決定: [roadmap.md](../roadmap.md)（W-11）
- モック: [mockups/folio-desktop](../../mockups/folio-desktop)

## 8. 2026-12-23 の更新（W-12 完了と残差）

W-12 の複数ウィンドウ・`ViewState` 分離・`Ctrl+Shift+T` の閉じたタブ履歴・起動時の複数ウィンドウ復元は実装済み（マージ 9fd1870、残制限の修正 0c85941・7690b7f）。`Shift`＋クリックの新ウィンドウ、任意の順序で閉じられるウィンドウ、元のウィンドウへの `Ctrl+Shift+T` 復元（元が無ければ再作成）、NewWindow の heading fragment も入った。`anti-webui-app` と `anti-webui-core` は `third_party/` に vendoring し、workspace の `[patch."https://github.com/bea4dev/AntiWebUI"]` で差し替えている。カーソル写像は書記素クラスタ境界へ丸める。

残っている Elyx 比較の差分は §4 のとおり（`Ctrl+E` キーヒント、未作成リンクの破線下線、パレット／カレンダーのスクリム、カードサムネイル、`Ctrl+V` 画像、SVG 寸法、node backend の添付、Interpreter の loading/timeout/stale、フォントの1ウェイト、入れ子キャップ 40px、snippet のシンタックスハイライトなし等）。W-12 の残りは共有 Undo/Redo のみ。
