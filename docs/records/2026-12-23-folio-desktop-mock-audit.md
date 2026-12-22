# Folio Desktop のモック更新と監査ループ（2026-12-23）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-23
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[apps/wiki-server](../../apps/wiki-server)、[mockups/folio-desktop](../../mockups/folio-desktop)

## 1. 変更

2026-12-23 に、Elyx モック（`mockups/folio-desktop`）を更新し、実装をモックに寄せ、4ラウンドの監査で P0/P1 を修正した。コミットは 86cfa48（モック更新）、df9a5fe と 71ae80c（レイアウト・トークン・カレンダー・インスペクタの実装）、e4f56b2（監査修正）である。旧シェルが既定のままなのは変わらない。

### 1.1 モック更新（86cfa48）

- タブバーを高さ 42px（上に 2px の余白）、タブを高さ 36px・文字 13px SemiBold・最小 100px・最大 180px にした。非アクティブの `×` はホバー時のみ出す。戻る/進む/`+` は 36×36px。
- ホームの並び替えを `surface` のセグメント枠（高さ 36、padding 2、gap 2）に 38×32px を3つ並べる形にした。右上のアイコンは 36×36px、間隔 8px。
- 上端の予約 42px を editor / home / links / calendar / palette / attachments で統一した。
- アイコンを Material Symbols Outlined の SVG に差し替え、`typeScale.tab` を 13 にした。

### 1.2 実装のモック寄せ（df9a5fe・71ae80c）

- スクリムを `folio_theme` の定数 `SCRIM` / `SCRIM_SOFT` / `SCRIM_FAINT` / `SCRIM_POPOVER` に統一した。
- ホーム/リンクのカードグリッドを中央寄せにした（220×176、6列、gap 16、部分行は左揃え、ヘッダもグリッド左端）。
- 表・コード・埋め込み・Interpreter のブレイクアウトを廃止し、本文 800px 内に収めた。幅広画像のみブレイクアウトを維持する。
- カレンダーの選択日を `ACCENT_QUIET` 背景＋`ACCENT` 文字＋`ACCENT` ドット＋SemiBold にし、今日は未選択時に `ACCENT` 文字/ドットのみ（背景なし）にした。日付オーバーレイは calendar のスクリム上に出し、palette / chooser / info / delete / lightbox 中は非表示にした。
- インスペクタは workspace RPC の `PageInfo.attributes` を追加し、`user.*` のみを「プロパティ」として read-only 表示する。更新/作成はアイコン付きフッター、削除は右下に置き、語数・タグ・別名・種類の行は削除した。`FakeSource` も attributes に対応した。

### 1.3 監査修正（e4f56b2）

- インスペクタの内部用語（`page` 行）を削除し、フッター化して上端から 180px の位置に置いた。`+` はタブ列の直後に移した。
- タスクチェックボックスの間隔を 10px にした。入れ子リストのインデントをレベルごとに固定 33px にした。
- 表のヘッダ行のみ `surface-raised` の面を持ち、本文行は背景色・縦罫線を持たないようにした。
- コードのハイライトは `fn` を `text-muted`、`hledger::parse` を `accent` にした。コピーアイコンを常時表示にした。
- ホームの定期ノート入口とカレンダー今日ボタンを時計（`SCHEDULE`）に、ホームのリンクソートを `LINK` にした。
- SemiBold フォント（`IBMPlexSansJP-SemiBold.otf`）を `WIKI_SANS_SEMIBOLD_FONT` として同梱し、`flake.nix`・`build.rs`・`main.rs` で登録した。
- ページ一覧の `thumbnail`（最初の attachment 埋め込み）を server の `list` と `workspace` の `Summary` に追加し、ホーム/リンクのカードで既存の画像プレースホルダスロットを表示するようにした。
- パレット検索はタイトル一致を本文一致より先に並べるようにした。

## 2. 監査ループ（最大4ラウンド）

| ラウンド | 判定 | 指摘 |
|---|---|---|
| 1 | FAIL | P0: インスペクタの種類行（`page`）。P1: タイトル重複、`+` の位置、インスペクタ構造 |
| 2 | FAIL | P1: インスペクタの位置、タスク間隔、入れ子インデント、表、コード色 |
| 3 | FAIL | P1: コピーアイコンの常時表示、時計/リンクのアイコン |
| 4 | FAIL | P0: リンク欄カードのサムネイル欠落 |

各ラウンドの指摘はすべて修正した。最終確認では P0/P1 は無く、P2 のみ残置した。最大4ラウンドの枠内で完了した。

## 3. 確認結果

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked --no-fail-fast` は gui 338 passed / 1 skipped（1件は実 Neovide を開く）。
- server は別作業の未コミット変更（`crates/protocol` 等）で現在コンパイルできず、テストは未実行（前回 90）。今回のサーバ側変更は model / store / transclude の thumbnail と workspace の attributes のみ。
- `perl scripts/check-doc-links.pl` でリンク切れが無いことを確認した。

## 4. 残制限・例外

- ホーム/リンクの画像は実画像ではなくプレースホルダのスロット（画像パイプライン未実装）。`Summary.thumbnail` があるときだけ出す。
- インスペクタの `user.*` は read-only で、編集・追加・削除は未実装。
- 未作成リンクは実線の下線（AntiWebUI の `LineLook` が bool underline のみで破線を持たない）。
- 埋め込みフォーカス時の `Ctrl+E` キーヒントは非表示。
- パレット/カレンダーのスクリムは全画面（モックは上端 42px から）。モーダル中に背面の top bar を操作させないための例外。
- 埋め込み・表・コードは本文 800px 内に収める（幅広画像のみブレイクアウト）。`!{{ }}` の合成ブロックは未実装でカラム幅。
- カードグリッドは中央寄せ。コードブロックのコピーは常時表示。
- P2 の未修正: 2-hop の子の行間で同じページが重複し得る。
- 埋め込みのリンク解除は Android と同じ単純解除で、2択確認ダイアログは将来の検討。フラグメント付き埋め込み・深さ3・深さ4以上のリンクフォールバック・読み取り専用プレビュー内のネスト埋め込み・未解決 Interpreter・未接続/エラー行は解除不可。
- W-11 の残りは W-4（Subscribe）と Elyx 比較で残ったデザイン差分（`Ctrl+E` ヒント、未作成リンクの破線、埋め込み解除の2択確認）。W-12 の残りは共有 Undo/Redo のみ。

## 5. 参照

- 実装状況: [status.md](../apps/folio/status.md) §1・§2・§3・§5・§7
- 設計: [design.md](../apps/folio/design.md) §3・§4・§5.1・§5.4・§6・§8・§10
- 計画と決定: [roadmap.md](../roadmap.md)（W-11・W-12）
- モック: [mockups/folio-desktop](../../mockups/folio-desktop)
