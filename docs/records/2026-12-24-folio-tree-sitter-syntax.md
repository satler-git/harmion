# 2026-12-24 コードハイライトの Tree-sitter 置換と独立 SyntaxPalette

状態: 記録 / 対象: Folio Desktop GUI（`apps/wiki-gui`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)

## 背景と結論

- 新シェルの手書き1行トークナイザ `apps/wiki-gui/src/highlight.rs`（453行、ledger/rust/json のみ、複数行コメント・複数行文字列に非対応、`fn` を `text-muted` に固定）を廃止し、`syntax.rs` に anti-webui-code の Tree-sitter `CodeHighlighter` ベースの実装を置いた。
- コードの色は UI テーマから派生させず、独立した `SyntaxPalette` にした。背景は `code-bg`（`#141419`）を維持し、全トークンが WCAG AA 4.5:1 以上を満たす低彩度ダーク配色にする。
- `anti-webui-code` の `CodeHighlighter` は組み込み14言語（rust / c / cpp / python / javascript / typescript / tsx / json / toml / yaml / markdown / html / css / bash / go、Alias 含む）を扱う。`ledger` / `hledger` は外部言語登録 API が無いため、`tree-sitter-ledger` を直接 `tree-sitter` クエリで使う。
- コードブロックのプレビューだけでなく、編集中のコードフェンスと snippet 埋め込み（`!` フェンス、`![[id]]`）の読み取り専用プレビュー・その場編集も着色する。

## 依存関係

- `tree-sitter = "0.27"` を追加。
- `tree-sitter-ledger` を `https://github.com/cbarrete/tree-sitter-ledger` の rev `d5f3973cfe2d42f98819336ce6334ada75b7696f` に固定して追加。crate に highlight query が無いため、ledger 用クエリ（コメント、日付/時刻、数量、ステータス、code、account、payee、commodity、option、ディレクティブ）を `syntax.rs` に持つ。
- `anti-webui` の `code` フィーチャーは参照境界ではなく実際のハイライト実装として使用する。

## SyntaxPalette と CodeTheme 変換

`syntax.rs` の `SyntaxPalette` が 18 トークン＋背景 `code-bg` を持つ。`CodeTheme` へ変換し、`CodeHighlighter` と ledger クエリの capture 名から `style_of` で引く。

- `comment` はイタリック。`keyword` / 制御構文 / ディレクティブ、`kind`（型・名前空間・モジュール・コンストラクタ）、`function`（関数・メソッド・組み込み関数）、`string` / `escape`、`number`（数値・真偽値・`constant.builtin`）、`constant`（定数・組み込み値）、`variable`、`property`（プロパティ・フィールド・引数・`variable.member`）、`operator`（演算子・埋め込み）、`punctuation`、`attribute`（属性・ラベル）、`macro_`（`function.macro`）、`tag`、`heading`（Markdown 見出し・太字）、`link` に割り当てる。
- Markdown の強調・斜体・リンク・リテラル・リスト・引用も同じパレットへ割り当てる。
- `fn` を `text-muted` に固定する旧モック規則は削除した。

| トークン（`SyntaxPalette` フィールド） | sRGB | `code-bg` 上のコントラスト |
|---|---|---|
| foreground（`foreground`） | `#D0D2DC` | 12.18 |
| keyword（`keyword`） | `#B5A7DB` | 8.32 |
| kind（`kind`） | `#8CB8C4` | 8.54 |
| function（`function`） | `#93A9DA` | 7.81 |
| string（`string`） | `#9EC9A7` | 9.94 |
| escape（`escape`） | `#8CC3C3` | 9.36 |
| number（`number`） | `#DFBF90` | 10.48 |
| constant（`constant`） | `#D7A692` | 8.53 |
| comment（`comment`） | `#878A96` | 5.34 |
| variable（`variable`） | `#C7CAD3` | 11.21 |
| property（`property`） | `#C8BBA6` | 9.72 |
| operator（`operator`） | `#A6AAB5` | 7.90 |
| punctuation（`punctuation`） | `#999DA7` | 6.76 |
| attribute（`attribute`） | `#CDA9B5` | 8.69 |
| macro（`macro_`） | `#C7A6D2` | 8.58 |
| tag（`tag`） | `#CC959F` | 7.31 |
| heading（`heading`） | `#CDB38F` | 9.13 |
| link（`link`） | `#9AAFE0` | 8.38 |

`SyntaxPalette` の全トークンが AA を満たすことを `every_syntax_token_clears_aa_against_code_bg` で検証する。

## 実装要点

- `syntax.rs`:
  - `thread_local` の `CodeHighlighter` と ledger 用 `LedgerState`。`CodeHighlighter` の ready シグナルが最初の UI ルート破棄で消えないよう、独立ルート（`create_root`）の `Owner` を保持する。
  - `highlight(language, code) -> Colors`。`ledger` / `hledger` は `LedgerState`、それ以外は `CodeHighlighter::highlight`。空・64KB 超（`SNIPPET_LIMIT`）は空（プレーン）。
  - built-in は `CodeHighlighter` が `(Language, 本文ハッシュ)` で最大512件キャッシュする。ledger は `(言語, 本文ハッシュ)` で最大256件、`HashMap`＋`VecDeque` の FIFO で保持する。
  - ledger は `Parser`、コンパイル済み `Query`、capture ごとの `Option<Rc<Style>>`、パターン長の rank を持つ。全 capture を範囲で塗り分け、重なりは外側から内側へ解決する。
- プレビュー:
  - 閉じたコードフェンスの `code_block_widget` は、全体を `code_lines_with_offsets` で行に分け、行ごとに `dyn_view` で着色する。`CodeHighlighter` が文法をコンパイル中なら `ready` を購読し、`Ready` で再描画する。
  - コード文字列はブロック全体を一度パースし、行に交差する色範囲をその行へ切り出す（複数行コメント・複数行文字列も行をまたいで正しく着く）。CRLF も行 offsets を保つ。
  - snippet の読み取り専用プレビューも同じ `code_line_view` を `dyn_view` で使う。`!` フェンスと `![[id]]` の両方が対象。
  - 未知言語・空言語・`text` はプレーン（`SyntaxPalette::foreground`）。
- 編集面:
  - ページエディタでコードフェンスにカーソル／選択がある間、または閉じていないフェンスは、`decorate_rows` の `LineLook.marks` に行ごとの色範囲を載せる。プレビューになるときは載せず、`Row::Block` の `code_block_widget` に任せる。
  - snippet 埋め込みのその場編集は `EditorOptions.code_language` に `content.language` を渡し、`editor_view` の snippet 用 `decorate`（`syntax_rows`）が `LineLook` に同じ色を載せる。ページ埋め込みの編集は `None`。
  - すべての `editor_view` に「syntax ready を読んで `editor.redecorate()` する」effect を置き、初回の文法コンパイル完了後にプレビュー・編集面とも再装飾する。
  - IME preedit 中は既存の `decorate_rows` / `syntax_rows` が直前の Row キャッシュを返し、パースと再装飾をしない。
- 旧 `highlight.rs` を削除し、`main.rs` のモジュール宣言と `editor_proof.rs` の参照を `syntax` に変更。`folio_theme.rs` の旧 `SYNTAX_KEY` / `SYNTAX_COMMENT` を削除し、`SYNTAX_STRING` / `SYNTAX_NUMBER` は成功・警告用の `SUCCESS` / `WARNING` に改名した（コード用パレットは独立）。

## テスト

- 追加（`syntax.rs` 4本）:
  - `every_syntax_token_clears_aa_against_code_bg`: 18 トークンのコントラストが 4.5:1 以上。
  - `ledger_highlights_comments_amounts_accounts_and_multiline_blocks`: ledger のコメント・金額・勘定科目・ブロックコメント・キーワード・文字列・定数・型。
  - `unknown_and_plain_languages_have_no_colors`: 未知言語と `text` は空。
  - `tree_sitter_rust_highlights_a_whole_block`: 非同期の文法 ready 後に Rust のキーワード・関数・コメント・文字列・数値が付く。
- 追加（`editor_proof.rs` 3本）:
  - `a_closed_rust_block_uses_the_tree_sitter_palette_after_its_grammar_arrives`: プレビューの `RichText` spans に keyword / function / comment（複数行コメントの2行目を含む）/ kind / number / string が付く。
  - `an_editing_rust_code_block_colours_its_lines_through_line_look`: コードフェンスを編集中に `LineLook` 経由で keyword / kind / number が付く。
  - `a_ledger_snippet_fence_preview_uses_the_syntax_palette`: `!` snippet fence の読み取り専用プレビューに ledger のコメント・勘定科目・金額が付く。
- 追加（`folio.rs` 1本）:
  - `a_snippet_embed_is_coloured_while_it_is_edited`: Folio の snippet 埋め込みその場編集で勘定科目・金額・コメントに色が付く。
- 削除: 旧 `highlight.rs` のテスト3本（行保存・ledger クラス・未知言語）。
- GUI 356 passed / 1 skipped、server 91 passed（合計 447 passed / 1 skipped）。

## スクリーンショット

- `.shots/after/code-rust.png`: Rust コードブロックのプレビュー（キーワード・型・関数・文字列・数値・属性・マクロ・複数行コメント）。
- `.shots/after/code-multilang.png`: TypeScript / Python / JSON のコードブロック。
- `.shots/after/code-ledger-snippet.png`: ledger snippet 埋め込み（`![[id:s1]]`）の行番号付きプレビュー。
- `.shots/after/code-snippet-fence.png`: ledger snippet fence（`!```hledger|ledger`）の読み取り専用プレビュー。
- `.shots/after/code-rust-editing.png`: Rust コードフェンスを編集中の `LineLook` 着色。

## モック・ドキュメント同期

- `docs/apps/folio/design.md` §5.1 / §5.3 / §10.1 / §10.3 と D-59 を同期。UI テーマから旧 `syntax-*` 4 トークンを外し、コード用パレットの表とコントラストを追加。§7 はコマンドパレット改善（B）で同期済み。
- `docs/apps/folio/status.md` の概要・表・実装メモ・制限・履歴・テスト件数を更新。
- `mockups/folio-desktop/tokens/colors.elyx`: 旧 `syntax-*` を廃止し、OKLCH の `code-*` 18 トークンを追加。
- `mockups/folio-desktop/tokens/colors-slate.elyx`: 旧 `syntax-comment` の上書きを削除（コード用パレットは UI 色相の比較対象外として既定のまま）。
- `mockups/folio-desktop/screens/editor.elyx` と `screens/embed.elyx` のコード行を `code-foreground` 基底＋`subrange` の `code-keyword` / `code-function` / `code-kind` / `code-property` / `code-variable` に更新。範囲は文字列の実際のインデックスに合わせた。
- モックは `elyx render` で editor / embed を書き出して着色を確認（一時出力は削除）。

## 制限

- 未知言語・空言語・64KB 超はプレーン。文法は初回にオフスレッドでコンパイルされ、完了まではプレーンに見える（ready 後に再装飾する）。
- built-in は `CodeHighlighter` のキャッシュ（512件）、ledger は独自キャッシュ（256件）。どちらも本文ハッシュベースで、編集で本文が変わると再パースする。
- ledger / hledger 以外の外部言語やカスタム文法は未対応（anti-webui-code に外部言語登録 API が無いため）。ledger は `tree-sitter-ledger` を直接使う専用経路。
- Interpreter の結果表示は従来の等幅プレーン（`text-muted`）のまま。snippet とコードフェンスが着色対象。
- テーマはプロセス内で固定の `SyntaxPalette::default()`。切り替え UI は無い。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: 447 passed / 1 skipped（GUI 356 passed / 1 skipped、server 91 passed）。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし。
- `nix develop --command cargo fmt --all -- --check`: 差分なし。
- `elyx diagnostics`: 0 errors / 0 warnings。
- `perl scripts/check-doc-links.pl`: 948 links checked / broken 0。
