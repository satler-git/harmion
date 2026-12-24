# 2026-12-24 旧シェル削除と Folio 既定化

状態: 記録 / 対象: Folio Desktop GUI（`apps/wiki-gui`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)

## 既定起動とフラグ

- `wiki-gui` はフラグなしで Folio シェルを起動する。`--folio-shell` は既存手順との互換のため受け付ける **無操作の deprecated フラグ**として残した（出力なし）。
- 残したフラグ: `--snapshot PATH`、`--page TITLE`、`--width N`、`--height N`、`--line-look-proof`、`--licenses`。`--line-look-proof` は `editor_proof.rs` の編集面実証ハーネスとして維持し、テーマも Folio のものを適用する。
- 削除した旧シェル専用フラグ: `--search`、`--query`、`--edit`、`--shelf`、`--links`、`--info`、`--empty`、`--outline`、`--focus-outline`、`--focus-tabs`、`--shortcuts`、`--tab`。

## 削除したもの

- 旧シェル専用モジュール: `runtime.rs`、`shell.rs`、`workspace_view.rs`、`sidebar.rs`、`inspector.rs`、`palette.rs`、`shelf.rs`、`outline.rs`、`overlays.rs`、`toolbar.rs`、`state_ops.rs`、`markdown.rs`、`markdown_render.rs`、`text.rs`、`gui_markdown_tests.rs`。
- `main.rs` の旧シェル状態（`Tab`、`SidebarMode`、`Inspector`、`PaletteMode`、`EditorState`、`PollGuard`、`PollUpdate`、`AppState`）、`boot` 経路、`app_theme()`、`display()`（Noto Serif CJK JP）、先頭の `#![allow(dead_code)]`。
- `ui.rs` の旧シェル専用ヘルパー: `dot`、`kbd`、`section_label`、`chip`、`vdiv`、`legacy_icon_button`、`icon_text_button`、`nav_row`、`divider`。`icon`（`editor_proof` から使用）、`ui_text`、`mono_text` は残した。
- `icons.rs` の旧シェル専用グリフ: `CALL_MADE`、`CHECK_CIRCLE`、`CLOUD_OFF`、`CODE`、`DESCRIPTION`、`EDIT`、`EXPAND_LESS`、`HISTORY`、`HUB`、`INFO`、`KEYBOARD`、`KEYBOARD_COMMAND_KEY`、`MANAGE_SEARCH`、`NOTE_ADD`、`QUESTION_MARK`、`TAG`、`TOC`、`VIEW_SIDEBAR`。Folio と今後のパレットで使うグリフだけにした。
- `neovide.rs` の旧シェル専用メソッド: `goto_line`（GUI→Neovim の行同期）、`status_label`、`has_window`。起動・接続・`WikiOpen` 送信・ウィンドウフォーカス・環境サニタイズなどの経路は残した。
- 依存: 旧 Markdown 表示専用の `anti-webui-markdown` を `apps/wiki-gui` と workspace の `Cargo.toml` から外し、`Cargo.lock` から関連パッケージ（`anti-webui-markdown` / `pulldown-cmark` / `unicase`）を更新した。`anti-webui` の `code` フィーチャーは残す。

## 移した共有コードと残した境界

- `text::excerpt_of` は [source.rs](../../../apps/wiki-gui/src/source.rs) の private helper へ移し、`text.rs` のテストも `source.rs` へ移した。
- `text::truncate_chars` は [folio.rs](../../../apps/wiki-gui/src/folio.rs) へ移した。
- `fixtures.rs` の定数（ジャーナル・予算・月次サマリ・読書・Rust の ID）は fixtures 内へ移し、未使用の `extract_fences` を削除した。`source::fixtures` 経由のフォールバックは維持する。
- `editor_proof.rs` の `link_at`、`StaticEmbedResolver` のテスト専用 API（`insert` / `opened` / `opened_attachments` / `retried_attachments`）、`folio_cards::card_grid` はテスト専用として `#[cfg(test)]` にした。
- 外部 Neovim 連携の [neovide.rs](../../../apps/wiki-gui/src/neovide.rs) は削除せず維持した（C で Folio のパレットへ接続）。LSP と `apps/wiki/nvim` は変更していない。
- `anti-webui` の `code` フィーチャーは [syntax.rs](../../../apps/wiki-gui/src/syntax.rs) に最小の参照境界（`CodeHighlighter` / `CodeTheme` の thread-local と取得関数）を置き、後続の Tree-sitter ハイライト置換で流用できるようにした。Folio の現行コードブロックは従来の `highlight.rs` のトークン表を使う。`neovide` は C で結線するまで局所的に `#[allow(dead_code)]` を付け、C のコミットで外した。
- テスト用の旧シェル Markdown テスト4本（`gui_markdown_tests.rs`）は旧パーサー削除に伴い削除した。ぐい/ヘルパー・`editor_proof`・`source`・`highlight`・`neovide`・Folio のテストは維持した。

## ドキュメント

- [design.md](../apps/folio/design.md) の設計の前提、ウィンドウ保存、フォント、旧シェル削除メモを更新した。
- [status.md](../apps/folio/status.md) の概要・表・GUI 節・フラグ・制限・W-11 行・D 行を更新し、旧シェル節を削除して削除後の事実へ置き換えた。Interpreter の折りたたみ記述（A の同期漏れ）も反映した。
- [composition.md](../apps/folio/composition.md)、[text-buffer.md](../apps/folio/text-buffer.md)、[roadmap.md](../../roadmap.md)、[apps/wiki/README.md](../../../apps/wiki/README.md) から「旧シェルが既定」「`--folio-shell` で起動」の記述を更新した。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: GUI 344 passed / 1 skipped（1件は実 Neovide を開く）、server 91 passed。合計 435 passed / 1 skipped。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし（C 完了後の最終確認で `neovide` の局所 allow を外す）。
- `nix develop --command cargo fmt --all -- --check`: 差分なし。
- `elyx diagnostics`: 0 errors / 0 warnings（この変更では `.elyx` を変更していない）。
- `perl scripts/check-doc-links.pl`: 942 links checked / broken 0。
