# 2026-12-24 Tree-sitter ハイライトの単一パイプライン化と Nix 対応

状態: 記録 / 対象: Folio Desktop GUI（`apps/wiki-gui`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)
関連: [前段の記録](2026-12-24-folio-tree-sitter-syntax.md)

## 目的

前段では「組み込み言語 = `anti-webui-code` の `CodeHighlighter`」「ledger/hledger = 直接 `tree-sitter`」の二経路で、`CodeTheme` 変換層と二重キャッシュを持っていた。機能追加の前に、`anti-webui` の `code` フィーチャー依存を完全に外し、全言語を直接 `tree-sitter` の単一パイプラインへ一本化した。あわせて Nix を対応言語に追加した。見た目・対応言語・性能・テスト挙動は維持する純粋なリファクタで、Rust と ledger の既存スクリーンショットはピクセル単位で一致した。

## 依存関係

- 削除: `apps/wiki-gui/Cargo.toml` の `anti-webui` フィーチャーから `code` を削除。`anti-webui-code` は `Cargo.lock` から消え、`anti-webui` の `code` フィーチャー経由の依存も外れた。
- 追加（すべて `[workspace.dependencies]` と `apps/wiki-gui/Cargo.toml` に直接依存として追加）:
  - `tree-sitter-bash = "0.25"`（0.25.1）
  - `tree-sitter-c = "0.24"`（0.24.2）
  - `tree-sitter-cpp = "0.23"`（0.23.4）
  - `tree-sitter-css = "0.25"`（0.25.0）
  - `tree-sitter-go = "0.25"`（0.25.0）
  - `tree-sitter-html = "0.23"`（0.23.2）
  - `tree-sitter-javascript = "0.25"`（0.25.0）
  - `tree-sitter-json = "0.24"`（0.24.8）
  - `tree-sitter-md = "0.5"`（0.5.4）
  - `tree-sitter-nix = "0.3"`（crates.io 0.3.0）
  - `tree-sitter-python = "0.25"`（0.25.0）
  - `tree-sitter-rust = "0.24"`（0.24.2）
  - `tree-sitter-toml-ng = "0.7"`（0.7.0）
  - `tree-sitter-typescript = "0.23"`（0.23.2）
  - `tree-sitter-yaml = "0.7"`（0.7.2）
- 維持: `tree-sitter = "0.27"`（0.27.3）と `tree-sitter-ledger`（git rev `d5f3973cfe2d42f98819336ce6334ada75b7696f` 固定）。
- `Cargo.lock` 上の `tree-sitter` は **0.27.3 の1バージョンのみ**。grammar クレートは `tree-sitter-language` 0.1 の `LanguageFn` を介して `tree-sitter::Language` へ変換され、`tree-sitter` 本体の重複は無い。`cargo tree -p harmion-wiki-gui -i tree-sitter` も `harmion-wiki-gui -> tree-sitter 0.27.3` の1経路だけ。

## `syntax.rs` の構成

- **言語一覧とクエリ解決**: `Language` enum に組み込み16言語（rust / c / cpp / python / javascript / typescript / tsx / json / toml / yaml / markdown / html / css / bash / go / nix）と内部用 `MarkdownInline`、`Ledger`（`ledger` / `hledger`）を持つ。`Language::from_name` は従来の別名（`rs`、`ts`、`py`、`jsx`、`sh`、`md` など）を維持し、`nix` は大小文字不問、`ledger` / `hledger` は同じ grammar へ寄せる。`highlight` の入力は従来どおり `{.rust}` や `rust,ignore` の先頭トークンを正規化する。
- **クエリ**: 各言語の grammars が公開する highlight 定数（C++/JavaScript/TypeScript/TSX は C/JS の合成、Markdown は block/inline と injection）を直接 `Query::new` する。ledger は既存の専用クエリ、Nix は `tree-sitter-nix` の `HIGHLIGHTS_QUERY` / `INJECTIONS_QUERY`。クエリごとのパターン長 `ranks` と capture ごとの token id を `Compiled` に保持する。
- **オフスレッド遅延初期化**: 専用ワーカースレッド `folio-syntax` が初回に文法とクエリをコンパイルする。結果はプロセス共通の `OnceLock<Mutex<HashMap<Language, Option<Arc<Compiled>>>>>` に載せる。未コンパイル言語の初回呼び出しは空（プレーン）を返し、`ui_channel` 経由の ready シグナルを購読する。`Runtime` は detached root（`create_root`）の `Owner` を保持し、UI ルートの張り替えで ready シグナルが破棄されないようにする。UI スレッドを文法コンパイルでブロックしない挙動は従来と同じ。
- **単一キャッシュ**: `Runtime.cache` の1つの `HashMap<(Language, u64), Rc<TokenRuns>>` と FIFO の `VecDeque` に、全言語（組み込み・Nix・ledger）の結果を載せる。キーは `(言語, 本文ハッシュ)`、上限は512件。キャッシュミス時のみスレッドローカルの `Parser` で本文全体をパースし、`QueryCursor` で capture を塗る。injection 先の文法が未コンパイルの間は「waiting」としてキャッシュせず、ready 後に再計算する（従来の挙動を維持）。
- **ペイント**: `QueryCursor` の capture を外側から内側へ、同じノードはパターン長が長いものを優先して塗る。文法の injection クエリ（Rust のマクロ、HTML の script/style、JavaScript のテンプレート、Markdown の inline、Nix のシェル注入など）を深さ最大2まで再帰処理する。
- **テーマ一本化**: `CodeTheme` 変換を廃止し、`SyntaxPalette`（18トークン＋`code-bg`、AA 4.5:1 以上は不変）へ capture 名を直接マップする。`TokenKind`（Foreground / Keyword / Kind / Function / String / Escape / Number / Constant / Comment / Variable / Property / Operator / Punctuation / Attribute / Macro / Tag / Heading / Link / Emphasis / Strong）をキャッシュに保持し、既存の exact capture マップとドット親フォールバックを再現する。AntiWebUI の `Style` / `Color` / `Signal` への変換は `Runtime::styles_for` と ready 通知の最外層だけに置き、parser・query・キャッシュ・トークンマップは UI 型から独立させた（将来の `crates/wiki-core` 切り出しを想定）。
- **既存仕様の維持**: 64KB 上限、未知言語・`text` 等のプレーンフォールバック、IME preedit 中の再装飾停止は変更なし。コードブロック/snippet のプレビュー（`dyn_view`）、編集面（`LineLook.marks`）、snippet 編集の `EditorOptions.code_language` はすべて同じ `highlight` API を使う。ledger も今回から非同期初期化になるため、UI テストは ready を待つように更新した。

## Nix 対応

- `tree-sitter-nix` 0.3.0 を追加。`nix`（大小文字不問）のクエリで `let` / `in` / `inherit` などのキーワード、attrset のプロパティ、`${...}` 補間、パス（`./flake.nix`）、コメント、`builtins`、組み込み関数、数値、文字列を既存 `SyntaxPalette` にマップする。
- テスト:
  - `nix_highlights_let_attrs_interpolation_paths_and_comments`: `let`/`in`、attrset、文字列補間 `${name}`（補間デリミタと値を範囲で確認）、パス、コメント、`builtins`、関数、数値の色を検証。
  - `a_closed_nix_block_uses_the_tree_sitter_palette_after_its_grammar_arrives`: 実際のコードフェンスプレビューで上記の着色を検証。
  - `every_builtin_language_compiles_and_colours_a_sample`: 全組み込み16言語＋ledger のサンプルが実際にコンパイル・着色されることを検証。
- `.shots/after/code-nix.png` を追加（Nix コードブロックの実 UI スクリーンショット）。

## 検証

- リファクタ前の `.shots/after/code-rust.png`・`code-ledger-snippet.png`・`code-snippet-fence.png` と、単一パイプラインで再描画した画像を `compare -metric AE` で比較し、**3枚とも差分 0 ピクセル**（Rust・ledger の着色品質と見た目が不変）。
- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: **450 passed / 1 skipped**（GUI 359 passed / 1 skipped、server 91 passed）。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし。
- `nix develop --command cargo fmt --all -- --check`: 差分なし。
- `elyx diagnostics`: 0 errors / 0 warnings（モックのトークン・画面は色を変更していない）。
- `perl scripts/check-doc-links.pl`: 950 links checked / broken 0。

## ドキュメント

- `docs/apps/folio/design.md` の D-59、§5.1、§5.3 実装メモ、§10.1、§10.3、旧シェル実装メモを、`anti-webui-code` 非依存の単一 `tree-sitter` パイプライン・Nix 対応・単一キャッシュ・直接 `SyntaxPalette` マッピングに更新。
- `docs/apps/folio/status.md` の概要・表・コード/Folio 実装メモ・制限・履歴・検証件数を更新し、対応言語一覧に `nix` を追加。
- `docs/README.md` に本記録を追加。前段の記録は履歴として残した。

## 制限

- 未知言語・空言語・64KB 超はプレーン。文法・クエリの初回コンパイル完了まではプレーンに見える。
- injection の追跡は深さ2まで。injection 先が未コンパイルの間は結果をキャッシュせず、ready 後に再計算する。
- キャッシュは単一の `(言語, 本文ハッシュ)`・上限512件で、編集で本文が変わると再パースする。
- `tree-sitter-nix` は crates.io 0.3.0 を使用（`tree-sitter-ledger` は git rev 固定を維持）。Nix の追加言語は `nix` 名のみで、`nixos` など別名は追加していない。
- `crates/wiki-core` への移動は行っていない。`SyntaxPalette` の色保持には現状 AntiWebUI の `Color` を使っているが、パイプライン本体（parser/query/キャッシュ/TokenKind）は UI 型から分離してある。
