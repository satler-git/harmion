# 2026-12-24 ネスト埋め込み Variant 1 改と正本モック同期

状態: 記録 / 対象: Folio Desktop GUI（`--folio-shell`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)、[mockups/folio-desktop](../../../mockups/folio-desktop)

## A. ネスト埋め込み Variant 1 改の本実装

- 対象: 解決済みページ埋め込み（`![[...]]`）の深さ1〜3。snippet（`!` フェンス・snippet の `![[id]]`）、Interpreter、未解決の非 Interpreter（Option C の36px一行）、添付画像、深さ4以上の通常リンクフォールバックは対象外として現行を維持した。
- 背景: ページ埋め込みのキャップ・本文から背景を外し、面の明度差で囲う旧 Variant を廃止した。snippet の `code-bg` とキャップは現行のまま。
- 字下げ: 深さごとの字下げを廃止し、全階層のタイトル・本文を同じ左端に揃えた。通常幅は 800px カラムの本文幅をフルに使う。
- ブラケット: 展開中の埋め込みだけを左 `[` ブラケット（2px 線＋8px 返し、8px ピッチ）で示す。折りたたみ時はブラケットを出さず、本文を隠してタイトル行だけを残す。
- 通常幅のブラケット位置: カラム左から -24px（深さ1） / -16px（深さ2） / -8px（深さ3）。カラム左外の余白へ逃がす。
- 狭い窓: 左マージンが `EMBED_BRACKET_GUTTER`（24px）未満のときはカラム左端に24pxの帯を確保し、深さ1の埋め込みフレームへ `padding-left: 24px` を付ける。ブラケットはカラム左から 0/8/16px、タイトル・本文は 24px 右の同じ左端に揃える。
- フォーカス: `CellFocus` に `direct_focus` を追加し、埋め込み自身のエディタホストまたは登録済み表セルにフォーカスがあるときだけ真にした。入れ子のエディタへフォーカスが移ると祖先の `direct_focus` は偽になり、編集中の階層のブラケットだけが `EMBED_BRACKET_FOCUS`（`accent` 0.9）になる。キャップ背景はフォーカスで変えない。
- キャップ: 高さ40px（深さ3は読み取り専用の36px）。タイトルは `TYPE_EMBED_TITLE` = 14px SemiBold（深さ3は `text-muted`）。左に折りたたみ（28px、シェブロン15px）、右に開く（28px）＋深さ1/2は `⋯`（28px）。深さ3は開くのみ。シェブロンの色は通常 `text-muted`、深さ3・折りたたみ時は `text-faint`。折りたたみシェブロンの背景はホバー時のみ `surface-hover`。
- 本文: `TYPE_EMBED_BODY` = 14px `text-muted`、`LINE_EMBED_BODY` = 1.65、上8px・下12px、左右0、子の間隔10px。編集可能な埋め込み先エディタも `EditorOptions.body_size` / `body_line_height` で 14px/1.65 にし、`ListMetrics::body` も本文サイズ・行高から導くようにした。
- メニュー: 深さ1/2の `⋯` は「ページで開く」「リンク解除」の2項目。`ELEVATED` 面＋1px `HAIRLINE` 枠＋角丸8px、項目は高さ28px・左右10px・12.5px。深さ3・フラグメントはメニューなし。snippet のメニューはコピー＋`⋯` の現行を維持。
- 定数: `folio_theme.rs` に `EMBED_CAP_HEIGHT` (40) / `EMBED_CAP_HEIGHT_READ_ONLY` (36) / `EMBED_BODY_PAD_TOP` (8) / `EMBED_BODY_PAD_BOTTOM` (12) / `EMBED_BODY_LINE_GAP` (3) / `EMBED_TITLE_GAP` (6) / `EMBED_BRACKET_GUTTER` (24) / `EMBED_BRACKET_PITCH` (8) / `EMBED_BRACKET_RETURN` (8) / `EMBED_BRACKET_WIDTH` (2) / `EMBED_BRACKET` (text-faint 0.7) / `EMBED_BRACKET_FOCUS` (accent 0.9) を追加し、`TYPE_EMBED_TITLE` を 13.5→14、`LINE_EMBED_BODY` を追加した。
- 実装箇所: [editor_proof.rs](../../../apps/wiki-gui/src/editor_proof.rs) の `page_embed_block_view` / `page_embed_cap` / `page_embed_body_view`、`EditorOptions` の `bracket_margin` / `direct_focus` / `body_size` / `body_line_height`、`CellFocus::sync_subtree_focus`、`embed_block_view` のページ埋め込み分岐。`folio.rs` のメインエディタは `breakout` と同じシグナルを `bracket_margin` に渡し、埋め込み先エディタへ引き継ぐ。
- テスト: `nested_page_embeds_are_flat_and_only_the_editing_level_bracket_is_accent` を追加し、通常幅でのタイトル・本文の左端一致、深さ1〜3のブラケット、背景なし、深さ2編集中のフォーカス、狭い窓の24px帯と 0/8/16px ブラケット、折りたたみ時のブラケット非表示を確認した。既存の `the_embed_menu_has_open_and_unlink_and_focusing_uses_a_quiet_cap` / `focusing_a_table_cell_in_an_embed_keeps_the_focus_cap` をブラケット色の検証に更新し、`tables_code_and_embeds_stay_inside_the_editor_column` / `a_narrow_window_keeps_wide_blocks_in_the_column_and_cells_clickable` を新しいフラットなキャップ幅・余白へ更新した。深さ4リンクフォールバック・未解決・Interpreter の既存テストは通る。
- スクリーンショット（`.shots/after/`）: `nested-embed-wide.png`（1440×900、深さ1〜3展開＋折りたたみ混在＋深さ4リンク）、`nested-embed-focus.png`（深さ2編集中、深さ2ブラケットのみ accent）、`nested-embed-single.png`（深さ1単体）、`nested-embed-narrow.png`（720×900、狭い窓の収まり）、`embed-boxed-snippet-interpreter.png`（snippet・Interpreter の箱型維持）、`nested-embed-menu.png`（2項目メニューと1px hairline 枠）。headless wgpu の一時テストはテストスレッドの既定スタックでは不足したため `RUST_MIN_STACK=8388608` で実行し、撮影後に一時テストを削除した。

## B. 正本モック・トークン・ドキュメント同期

- [tokens/type.elyx](../../../mockups/folio-desktop/tokens/type.elyx): `caption` (12) / `detail` (12.5) / `micro` (10) / `card-title` (16) / `card-excerpt` (11.5) / `embed-title` (14) / `embed-body` (14) / `inline-code` (14) / `code-editor` (13.5) を追加。
- [screens/embed.elyx](../../../mockups/folio-desktop/screens/embed.elyx): Variant 1 改の全状態へ更新。通常幅（深さ1〜3展開・折りたたみ深さ3・深さ4リンク）、狭い窓（720）、フォーカス（深さ2のみ accent）、メニュー（2項目＋1px hairline 枠）、折りたたみ、深さ2/3/4、snippet（箱型維持）、未解決（Option C）を含む。snippet と未解決の状態は既存を維持した。
- [screens/editor.elyx](../../../mockups/folio-desktop/screens/editor.elyx): 表を角丸10px・外枠1px `hairline`・列間縦罫線1px `hairline`・ヘッダ行 `surface-raised`・本文行背景なしに更新。インデントガイドを親マーカーの5pxドット中心（x=37）の2px実線にした。埋め込みを Variant 1 改の深さ1表現（背景なし・左ブラケット・14pxタイトル/本文）に置き換えた。
- [screens/home.elyx](../../../mockups/folio-desktop/screens/home.elyx) / [screens/links.elyx](../../../mockups/folio-desktop/screens/links.elyx): カードのテキスト本文を4辺18pxのコンテンツ下端まで満たし、はみ出すカードだけ下端26pxフェード（0%/35%/100%）にした。カード間はグループ内縦横16px、`links.elyx` の由来境界を32px、ホーム行間を16pxにした。2-hop アンカーは子ガイドをやめ、カード自身の左3px `accent` ボーダー＋角丸12pxクリップにした。
- [screens/palette.elyx](../../../mockups/folio-desktop/screens/palette.elyx): 入力欄と候補の区切りを1px `hairline-strong` にし、見出しジャンプの左アイコンを `#` に、候補行へ `H2`/`H3` ラベルと28pxの入れ子インデントを追加。検索時のみ現れる「ホーム」コマンドの状態 `paletteHome`（`Ctrl+T` ヒント）を追加した。選択行は枠線なしの `surface-hover` を維持。
- [screens/inspector.elyx](../../../mockups/folio-desktop/screens/inspector.elyx): `user.*` を read-only の素の行（箱・背景・hover なし）にし、更新/作成をテキストのみの `YYYY-MM-DD HH:MM` にした。パネル padding を 20px にした。
- [screens/dialogs.elyx](../../../mockups/folio-desktop/screens/dialogs.elyx): 同名リンク選択からアクセント枠を外し、選択=`surface-hover` / hover=`surface-raised` / 非選択=`surface` の3例にした。削除確認のキャンセルを枠線なしの `surface` 面にした。
- [screens/interpreter.elyx](../../../mockups/folio-desktop/screens/interpreter.elyx): 結果本文の行を14px `text-muted` に揃え、メニューの状態 `interpreterMenu`（「参照をコピー」「リンク解除」、`elevated` 面＋1px `hairline` 枠）を追加した。
- 下書き `mockups/folio-desktop/drafts/nested-embed-variant1-revised.elyx` は実装完了に伴い削除した。
- ドキュメント: [design.md](../apps/folio/design.md) §5.3 を Variant 1 改・実装メモ・残制限へ書き換え、§5.5 に Interpreter 本文の色・サイズ・メニューを追記、§12 のモック同期状況・未追随リストを整理した。[status.md](../apps/folio/status.md) の概要・履歴・W-11 概要を更新し、[docs/README.md](../README.md) に本記録を追加した。
- Elyx 検証: 変更した `.elyx` に `elyx normalize -w` を実行し、全体 `elyx diagnostics` は 0 errors / 0 warnings。`embed.elyx` の通常幅・狭い窓・フォーカス・メニュー・折りたたみ・深さ3/4、`editor.elyx`、`home.elyx`、`links.elyx`、`palette.elyx`、`inspector.elyx`、`dialogs.elyx`（同名選択・削除）、`interpreter.elyx`（結果・メニュー）をレンダリングして確認した。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: 437 passed / 1 skipped（`harmion-wiki-gui` 346 passed / 1 skipped、`harmion-wiki-server` 91 passed）。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし。
- `nix develop --command cargo fmt --all -- --check`: 差分なし。
- `elyx diagnostics`: 0 errors / 0 warnings。
- `perl scripts/check-doc-links.pl`: 938 links checked / broken 0。

## 残り

- モック未追随: タブバーの戻る/進むコントラスト、ライトボックスの閉じるボタン位置とスクリム濃度、固定高フレームでは見えないボトム120px。
- 実装の残制限: リンク解除は単純解除のみ（2択確認ダイアログは将来の検討）、深さ3・深さ4フォールバック・フラグメント・読み取り専用プレビュー内のネスト埋め込みは解除不可、未解決 Interpreter・未接続/エラーは解除不可、フォーカス時の `Ctrl+E` キーヒントなし。入れ子のキャップ内メニューボタンをクリックするとフォーカスが祖先エディタへ移り、その階層のブラケットが一時的に `accent` になることがある。
