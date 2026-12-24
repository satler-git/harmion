# 2026-12-24 実UIフィードバック第5弾（`Ctrl+K` ホームコマンド、ネスト Variant 1 改、カレンダー今日/選択分離案）

## A1. `Ctrl+K` から一時ホームを開くコマンド

- `PaletteAction::Home` を追加。`refresh_palette_inner` で検索語が空のときは出さず、`ホーム` または `home`（大文字小文字を区別しない）のときだけコマンド行を出す。設定と同じく、同じ語の完全一致ページがあってもコマンド行を並べ、作成行を抑制し、検索結果が空でも「見つかりません」を出さない。
- コマンド行は `ホーム`、ショートカットヒント `Ctrl+T`、Lucide `House` アイコン。選択するとパレットを閉じて `open_home()`（`Ctrl+T` と同じ一時ホーム）を開く。Frecency には記録しない。
- パレット内で `Ctrl+T` を押しても同様にホームを開く（`palette_handle_key`）。
- `icons.rs` に `HOME`（Lucide `house`、U+E0F5）を追加し、使用グリフは45個に。
- テスト: `palette_home_command_only_when_searching_home_or_home_in_english`（空入力で非表示、`ホーム`/`home` でコマンド＋`Ctrl+T`、作成行なし、Enter で一時ホーム）、`palette_ctrl_t_opens_home_from_the_keyboard`。
- スクリーンショット: `.shots/round5-palette-home.png`（`ホーム` 入力時、コマンド行と `Ctrl+T` ヒント、House アイコン）。
- `docs/apps/folio/design.md` §7 にホームコマンドの条件・ショートカット・作成行抑制を追記。

## B1. ネスト埋め込み Variant 1 改（字下げなし・背景なし・左ブラケット）

- 新下書き `mockups/folio-desktop/drafts/nested-embed-variant1-revised.elyx`（トップレベル `nestedEmbedVariant1Revised`）、レンダリング `.shots/drafts/nestedEmbedVariant1Revised.png`。旧 Variant 1/2 の下書きと PNG は整理して削除した。
- 段ごとの字下げを廃止: 深さ1〜3のキャップ左端・本文左端を完全に同じ x に揃えた。以前の `padding-left: 28px` を深さ2・3・折りたたみから削除。幅は全階層でカラム右端までフル。
- 通常幅1440×900: カラム 800px（左320）。全深さのキャップ/本文左端は絶対 x=360、右端 1160（幅800）、タイトルグリフ x=394。ブラケットは絶対 x=336 / 344 / 352（カラム左から -24 / -16 / -8）、ピッチ8pxで左マージンへ逃がす。
- 狭い窓720×900: カラム 560px（左80）の左端に最大3本分の24px帯だけを確保。ブラケットは絶対 x=1920 / 1928 / 1936（カラム左から 0 / +8 / +16）、全深さのキャップ/本文左端は 1944（帯の直後）、右端 2480（幅536）。深さ2/3で追加のインセットはない。
- 背景面はキャップ・タイトル行・本文とも全階層で塗らない（`bg` のみ）。左 `[` ブラケットは2px線＋8px返し、非フォーカスは `text-faint`（opacity 0.7）。折りたたまれた深さ3「レシートの保管」はブラケットなし・字下げなし。
- フォーカス例（1440×540）: 深さ2のブラケットだけ `accent`（opacity 0.9）、他は `text-faint`。背景面・枠線は追加しない。
- キャップ高40px（深さ3は36px）、タイトル14px SemiBold、本文14px。深さ3は読み取り専用で展開し、短い本文＋折りたたみシェブロン＋開くのみ。
- 注記: キャップ左端と本文左端は全深さで同じ x だが、キャップ内の折りたたみボタン（28px）＋間隔6pxのぶん、タイトル文字の左端は本文左端より34px右（深さによらず一定）。折りたたみUIをタイトル行に置く従来の言語を維持したため。
- `elyx normalize -w` 済み、全体 `elyx diagnostics` 0 errors / 0 warnings。

## B2. カレンダー「今日」「選択」「デイリーノート」の分離案（3パターン）

- 新下書き `mockups/folio-desktop/drafts/calendar-today-indicators.elyx`。トップレベル `calendarTodayOptionA/B/C`（各1440×900、2026年12月、今日=24、選択=18（ノートあり）/20（ノートなし））。
- 全案共通: **ドットは厳密にデイリーノートが存在する日専用**。今日・選択日であってもノートがあれば `text-faint` の4pxドットを出し、なければ出さない。今日と選択は背景・文字・太さで区別する。今日が選択中なら選択の見た目を優先し、ドットはノート有無だけで決まる。
- 案A: 今日=`surface-raised` 面＋`text-muted` 文字（Regular）、選択=`accent-quiet` 面＋`accent` 文字（SemiBold）。
- 案B: 今日=`surface-raised` 面＋`text-muted` 文字（Regular）、選択=面なし＋`accent` 文字（SemiBold）。
- 案C: 今日=`surface-raised` 面＋`text` 文字（Regular）、選択=`accent-quiet` 面＋`accent` 文字（Regular・太字なし）。
- 各ボードに月カレンダー、2倍サイズの状態サンプル（今日・非選択・ノートあり/なし、今日・選択・ノートあり/なし、別の日・選択・ノートあり/なし、別の日・通常・ノートあり/なし）、凡例パネルを配置。今日＋選択は選択の見た目になる旨も凡例に明記。
- レンダリング: `.shots/drafts/calendarTodayOptionA.png` / `calendarTodayOptionB.png` / `calendarTodayOptionC.png`（Elyx の注釈込み 1696×953。`--no-annotations` で 1440×900 のクリーン出力も可能）。
- `elyx normalize -w` 済み、全体 `elyx diagnostics` 0 errors / 0 warnings。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: GUI 345 passed / 1 skipped（実 Neovide）、server 91 passed、合計 436 passed / 1 skipped。
- `perl scripts/check-doc-links.pl`: 934 links checked / broken 0。
- 下書き・PNG は未追跡（コミットしない）。
