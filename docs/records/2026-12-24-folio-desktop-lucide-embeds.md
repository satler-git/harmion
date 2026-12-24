# 2026-12-24 実UIフィードバック第3弾（Lucide移行・カレンダー復帰・pending/未解決の確定）

## 依頼と範囲

アイコンを Lucide へ移行し、カレンダーの「今日に戻る」ボタンを条件表示のアイコンボタンへ変更。C2 の確定として pending 添付 Option B・未解決の非 Interpreter 埋め込み Option C を本実装し、正本モックへ反映した。折りたたみシェブロンの背景を開閉状態で統一し、pending→画像のレイアウトシフト対策の可否を確認・実装した。ネスト埋め込み（C1）は右端フル幅・左の極小マークのみの Option C/D を Elyx 下書きとして作成した（未実装）。

## アイコンの Lucide 移行

- 現行の Material Symbols Outlined は `anti-webui-symbols-outlined` の1アイコン=1専用フォントで、`icon()` が `text(symbol.ch)` を描く方式だった。Lucide の公式 npm パッケージ `lucide-static@1.96.0` に `font/lucide.ttf`（1,082,164B、1グリフ=1つの Unicode 私用領域）と `LICENSE`（ISC、Feather 由来の帰属を含む）が含まれており、**同じ描画方式のまま移行できた**。
- `apps/wiki-gui/assets/lucide.ttf` と `apps/wiki-gui/assets/lucide-LICENSE.txt` を同梱。`apps/wiki-gui/src/icons.rs` に使用グリフ44個（従来43個＋カレンダー復帰の `LocateFixed`）のコードポイントを定数化し、全 `icon(icons::...)` 呼び出しは変更なしで切り替えた。全グリフが1つの共有フォント（family `lucide-local`）を指すため、`icon()` の thread-local 登録は初回の1回だけになる。
- 主な対応: CLOSE=X, ADD=Plus, ARROW_BACK/FORWARD=ArrowLeft/ArrowRight, WARNING=TriangleAlert, CHECK=Check, MORE_HORIZ=Ellipsis, OPEN_IN_NEW=ExternalLink, CONTENT_COPY=Copy, CALENDAR_MONTH=Calendar, CALENDAR_TODAY=CalendarCheck, SCHEDULE=Clock, LOCATE_FIXED=LocateFixed, LINK=Link, LINK_OFF=Unlink, SEARCH=Search, ADD=Plus, SETTINGS=Settings, SORT=ArrowUpDown, DELETE=Trash2, PHOTO=Image, REFRESH=RefreshCw, EDIT=Pencil, DESCRIPTION=FileText, NOTE_ADD=FilePlus2, CHECK_BOX=SquareCheck, CHECK_BOX_OUTLINE_BLANK=Square, CHECK_CIRCLE=CircleCheck, QUESTION_MARK=CircleHelp, KEYBOARD=Keyboard, KEYBOARD_COMMAND_KEY=Command, HUB=Network, BLOCK=Ban, TAG=Tag, TOC=List, VIEW_SIDEBAR=PanelLeft, INFO=Info, HISTORY=History, CALL_MADE=ArrowUpRight, CLOUD_OFF=CloudOff, CODE=Code, EXPAND_MORE=ChevronDown, EXPAND_LESS=ChevronUp, CHEVRON_LEFT/RIGHT=ChevronLeft/ChevronRight。
- `apps/wiki-gui/Cargo.toml` から `anti-webui-symbols-outlined` を削除（`Cargo.lock` の wiki-gui 依存も更新）。ライセンスは ISC で問題なく、Nix ビルドは cargo の `include_bytes!` が git 管理の同梱ファイルを読むため追加の Nix 依存は不要。
- 検証: 全画面（ホーム、タブ、エディタ、埋め込み、カレンダー、インスペクタ、削除確認）の撮影でアイコンが Lucide の線画として描画されることを確認。`.shots/round3/r3-*.png`。

## カレンダーの「今日に戻る」

- テキスト「今日」を廃止し、28pxの `LocateFixed` アイコンボタン（`surface-raised`、hover `surface-hover`、アクセシビリティラベル「今日に戻る」）へ変更。
- **今月を表示している間はボタンを描画しない**。前月/翌月へ移動したときだけ右上に出し、押すと今日の月・日へ戻って再び非表示になる。ヘッダの `‹ 月 ›`、5/6週可変、ドット余白は前回どおり。
- テスト: `calendar_selected_day_today_and_month_label_follow_the_mockup` で今月時の非表示、`calendar_moves_months_and_opens_a_daily_page_for_the_clicked_day` で別月移動→アイコンで復帰→再非表示を確認。

## pending 添付（Option B）と未解決埋め込み（Option C）

- **pending 添付**: 高さ48pxのコンパクト行（`surface-raised`・角丸10px・左右12px）に、画像アイコン15px・等幅ファイル名13px（`text-muted`）、右に「同期待ち」12px（`text-faint`）・再読み込み28px/15px（`text-muted`）を置く。旧120pxの空箱は廃止。`editor_proof::pending_attachment_view`、正本モック `mockups/folio-desktop/screens/attachments.elyx` の `attachmentPending` を更新。
- **未解決の非 Interpreter 埋め込み**: キャップなし・下端線なしの高さ36pxの1行（`surface`・角丸8px・左12px/右8px）。左に `LINK_OFF` 14px `text-faint` と対象名 13px `text-muted`、右端に28pxの `⋯`（`MORE_HORIZ` 14px `text-faint`）。警告色・警告アイコン・開くアイコン・枠線は出さない。メニューは「参照をコピー」と解除可能なら「リンク解除」。`editor_proof::unresolved_embed_view`、正本モック `embed.elyx` の `stateUnavailable` を更新。Interpreter の未解決プレースホルダは対象外で従来どおり。
- 旧ドラフト `mockups/folio-desktop/drafts/pending-unresolved-drafts.elyx` と旧 `nested-embed-drafts.elyx`（案A/B）は削除し、`nested-embed-drafts.elyx` を新しいネスト C/D 下書きに置き換えた。

## pending→画像のスクロールアンカー補正

- AntiWebUI の `NodeRef::offset_in` / `scroll_offset` / `scroll_to` / `on_resized` で実装可能だったため対応した。
- `BufferView` に文書スクロールコンテナの `NodeRef`（`.node_ref(view.scroll)` を `document_row` の `overflow_y_scroll` 行に付与）を追加し、`EditorOptions.scroll` として `editor_view` → `decorate_rows` → `embed_block_view` → `attachment_block_view` へ渡す。`FolioState.pending_attachments` に pending 行を表示中の occurrence path を記録する（`EmbedResolver::note_pending_attachment` / `take_pending_attachment`、`FolioEmbedResolver` が実装）。
- 解決済み画像のルートコンテナに `on_resized` を付け、初回レイアウトで高さ増分 `new_height - 48px` を求める。画像上端がビューポート上端より上（`offset_in(scroll).y < scroll_offset().y`）なら、増分をスクロールオフセットに足して下の内容の見た目位置を保つ。画像上端が画面内・スクロールしないページでは何もしない。`corrected` フラグで一度だけ実行する。
- テスト `pending_attachment_resolution_keeps_the_scroll_anchor`: 長い本文の途中に pending 行を置き、画像上端がビューポート上端より上になるまでスクロールしてから解決し、下の段落のビューポート位置が変わらないこととスクロールオフセットが増えることを確認。

## 折りたたみシェブロンの背景

- コードは以前から `toggle` の背景を `.hover` のみで `surface-hover` にしており、開閉状態での分岐はなかった。前回の折りたたみスクリーンショットで背景が見えたのは、折りたたみ直後にポインタがトグルの上に残ってホバー状態になっていたため。撮影時にポインタを外して、通常は透明・ホバー時のみ背景であることを確認し、テスト `the_embed_fold_button_background_is_hover_only_in_both_states` を追加した（展開時/折りたたみ時ともに、通常は透明・ホバーで `surface-hover`）。

## B: ネスト埋め込み（C1）の Elyx 下書き C/D

`mockups/folio-desktop/drafts/nested-embed-drafts.elyx` に2案。通常幅1440×900と狭い窓720×900を併記したボード（各2520×936）。全階層で右端をカラム幅いっぱいに揃え、全周枠線・右パディングなし。深さ1 cap=`surface-raised`/body=`surface`、深さ2=`code-bg`、深さ3=`bg`、キャップ高40px（深さ3は36px）・タイトル14px SemiBold・本文14px。深さ3は折りたたみシェブロン＋タイトル＋開くのみ。

- **Option C（左 `[` ブラケット）**: 1.5px の `text-faint`（opacity 0.65）をピッチ9pxで重ねる。通常幅はカラム左外へ x=-42/-33/-24 に逃がし、本文・キャップは800pxフル幅。狭い窓はカラム内 x=0/9/18 に収め、本文左インセットは深さに応じ 12/17/22px。可視のブラケットは上キャップ〜本文〜短い下端の返し。
- **Option D（左端に細い縦線 n 本）**: 1px の `text-faint`（opacity 0.55）を5px間隔。通常幅は x=-15/-10/-5 に置き、狭い窓は x=0/5/10 に収める。本文左インセットは深さに応じ 12/17/22px。下端の返し・囲み枠なし。縦線の終端で階層の終わりが読める。
- レンダリング: `.shots/drafts/nestedEmbedOptionC.png` / `.shots/drafts/nestedEmbedOptionD.png`。`elyx normalize -w`、`elyx diagnostics` 全体で errors 0 / warnings 0。実装は未着手で、承認後に design と正本モックへ反映する。

## 検証と残り

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: GUI 343 passed / 1 skipped（実 Neovide）、server 91 passed、合計 434 passed / 1 skipped。
- 正本モック `attachments.elyx` / `embed.elyx` を `elyx normalize -w`・`elyx diagnostics`（errors 0 / warnings 0）で確認し、`attachmentPending` / `stateUnavailable` をレンダリングして確認。
- 一時撮影テストは削除済み。`.shots/` と `mockups/folio-desktop/drafts/` は未コミットで残す。
