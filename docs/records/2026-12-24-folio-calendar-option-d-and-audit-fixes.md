# 2026-12-24 カレンダー案Dの実装とUI監査修正（トークン分離・定数化）

状態: 記録 / 対象: Folio Desktop GUI（`--folio-shell`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)、[mockups/folio-desktop](../../../mockups/folio-desktop)

## A. カレンダー案Dの本実装

- 採用案: 案D（今日＝色・細枠、選択中＝無彩色面）。パネル背景は `elevated`。
- 今日（未選択）: `accent` 文字＋SemiBold＋1px `accent` アウトライン。この1pxアウトラインは「今日」の基準点にのみ使う意図的な例外として、[design.md](../apps/folio/design.md) に明記した。
- 選択中: `surface-hover` 面＋`text`（Regular）。
- 今日かつ選択中: `surface-hover` 面＋`accent` 文字＋SemiBold＋1px `accent` アウトライン（両方維持）。
- ドット: 厳密にデイリーノートが存在する日専用（今日・選択中でもノートの有無だけで判定、`text-faint` 4px）。今日/選択の目印には使わない。
- 数字: 13px（`typeScale.tab`）、行高1.0、ドット間隔3px。
- hover: 選択セルには hover を付けず選択面を保つ。非選択セルだけに `surface-hover` の hover を当てる。
- 週数・パネル高: その月に必要な 5/6 週、316/362px の可変。2026年12月は5週・316px。
- 「今日に戻る」は `LocateFixed` の28pxボタンで、今月表示中は非表示・別月表示中だけ右上に出す（既存挙動を維持）。
- 正本モック `mockups/folio-desktop/screens/calendar.elyx` を案Dに更新（2026年12月、今日24、選択18、デイリーノート: 2/5/8/11/14/18/21/25/28/30、5週・316px、パネル `elevated`、日付オーバーレイ 12月24日）。`drafts/calendar-today-indicators.elyx` は削除。
- テスト: `calendar_selected_day_today_and_month_label_follow_the_mockup` を案Dの状態遷移（今日＋選択、選択解除後の今日、通常日、ノート有無、選択セル hover 維持、パネル `elevated`）に更新。
- スクリーンショット: `.shots/after/calendar-option-d-current.png`（通常月・今日24・選択18・ノート有無）、`.shots/after/calendar-option-d-other-month.png`（2027年1月・`LocateFixed` 表示）。

## B. 監査指摘の修正・定数化

- `elevated` を `surface-raised` から分離: `#1F2027` → `#23232C`（slate は `#1F242C`）。[folio_theme.rs](../../../apps/wiki-gui/src/folio_theme.rs)、[colors.elyx](../../../mockups/folio-desktop/tokens/colors.elyx)、[colors-slate.elyx](../../../mockups/folio-desktop/tokens/colors-slate.elyx)、design §10.1 を揃えた。同名リンク選択の非選択 hover `surface-raised` がパネルに溶けなくなった。
- ポップアップメニュー（埋め込み・Interpreter・未解決埋め込み）に1px `hairline` 枠を追加。メニュー項目に `min_h(28)` を付与。
- `theme()` の `focus_ring` / `field_focus_ring` / `scrim` / `text_selection` / `scrollbar` を `FOCUS_RING` / `FIELD_FOCUS_RING` / `SCRIM_THEME` / `TEXT_SELECTION_SOFT` / `SCROLLBAR` に切り出した。
- 角丸定数: `RADIUS_PANEL (12)` / `BLOCK_RADIUS (10)` / `RADIUS_CONTROL (8)` / `RADIUS_TILE (7: タブ・並び替え・カレンダーセル)` / `RADIUS_ICON (6)` / `RADIUS_ACTION (5)` / `RADIUS_TINY (4)` / `RADIUS_ROUND (3)` / `RADIUS_DOT (2)`。pending 添付の直書き10pxを `BLOCK_RADIUS` に統一。
- パネル・カレンダー・アイコンボタン定数: `PANEL_WIDTH_*` / `PANEL_PADDING (20)`（info の22pxを20pxに統一）/ `CALENDAR_*`（高さの `94px` を各寸法から導出）/ `HIT_TARGET (28)` / `ICON_BUTTON (36)` / `BUTTON_HEIGHT (30)` / `LIGHTBOX_CLOSE (32)`。
- ヒットエリア: 埋め込みメニュー項目を28px以上に。タスクチェックボックスは見た目16pxを維持しつつ28px相当のクリック領域に（行高は維持）。折りたたみシェブロンは幅28pxのヒット領域（行高は維持）。
- タイポグラフィ定数: `TYPE_*`（display/h1/h2/h3/body/small/label/caption/detail/micro/card/embed/inline-code など）と `LINE_*`（body/code/editor/embed/title/excerpt/calendar/chooser）を導入し、新シェルの直書きを置換。`tokens/type.elyx` への追加反映は次ターンのモック同期で行う。
- 状態を伝えるテキスト（同期待ち・一部・未接続・実行できませんでした・エラー詳細・参照不可・競合の項目・非画像添付名・空状態）を `text-faint` から `text-muted` へ。構文記号・ドット・H1 などの構造プレフィックス・コード行番号は `text-faint` のまま。
- `ui.rs` の旧シェル用 `icon_button` を `legacy_icon_button` に改名し、`toolbar.rs` / `markdown_render.rs` の呼び出しを更新。旧シェル本体・旧18アイコン・`anti-webui-code` は維持。
- 未使用コード: `has_windows`、`info_field`、`CANVAS` を削除。`fixtures::excerpt` を削除し、本番の `source.rs` は `text::excerpt_of` を直接使う。
- ドキュメント修正: design §5.3 の未解決埋め込み角丸（10px→8px）、§12 の旧「テキスト『今日』」、§12 のカレンダー記述、status の同名リンク選択（`accent` 1.5px 枠→枠なし・`surface-hover`）、status の未解決角丸、status のカレンダー記述を最新実装に合わせた。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui --offline`: 345 passed / 1 skipped（実 Neovide）。
- `nix develop --command cargo nextest run -p harmion-wiki-server --offline`: 91 passed。
- 合計 436 passed / 1 skipped。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし。
- `elyx normalize -w mockups/folio-desktop/screens/calendar.elyx`、全体 `elyx diagnostics`: 0 errors / 0 warnings。
- 追加・更新テスト: カレンダー案Dの状態（今日/選択/今天選択、ドットのノート有無、選択セル hover、パネル `elevated`）、埋め込みメニューの1px `hairline` 枠と28pxヒット領域、タスク/折りたたみのヒット領域と行高維持。
- 監査修正のスクリーンショット: `.shots/after/chooser-hover.png`、`.shots/after/embed-menu.png`、`.shots/after/interpreter-menu.png`。

## 残り（次ターン）

- ネスト埋め込み Variant 1 改の本実装と、未追随の正本 `.elyx` モック一括更新。
- `tokens/type.elyx` への `TYPE_*` 追加反映（必要なら）と、モック側の旧記述の更新。
