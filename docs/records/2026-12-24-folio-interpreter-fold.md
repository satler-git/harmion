# 2026-12-24 Interpreter 結果の折りたたみ対応

状態: 記録 / 対象: Folio Desktop GUI（`--folio-shell`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)、[mockups/folio-desktop](../../../mockups/folio-desktop)

## 実装

- 対象は通常の結果表示（`EmbedState::Resolved` で本文 `content.body` が空でない Interpreter ブロック）のみ。エラー・未接続・未解決（1行表示）と深さ4以上のプレーンテキストにはシェブロンを出さない。
- [editor_proof.rs](../../../apps/wiki-gui/src/editor_proof.rs#L3780) の `interpreter_block_view` に widget ローカルの `collapsed` シグナルを追加し、本文を `dyn_view` で切り替えるようにした。折りたたみ状態は Content に保存しない。
- [interpreter_cap](../../../apps/wiki-gui/src/editor_proof.rs#L3896) は本文があるときだけ `Option<Signal<bool>>` を受け取り、上キャップ左端に snippet 埋め込みと同じ折りたたみシェブロン（28pxヒット領域、通常透明、ホバー時のみ `surface-hover`、角丸6px、15px `text-faint`、`EXPAND_MORE` / `CHEVRON_RIGHT`）を置く。プロバイダ名・種別はその右に並ぶ。
- 折りたたみ時はキャップの `dyn_style` で下2隅も `BLOCK_RADIUS`（10px）にし、4隅を揃える。右端の再実行アイコンと `⋯` メニューはそのまま残す。展開・折りたたみは即時切替でアニメーションを持たない。
- 既存のメニュー（「参照をコピー」「リンク解除」）、再実行、本文の下端1px `hairline-strong` ボーダー、行高・文字サイズは変更していない。

## テスト

- `an_interpreter_result_folds_from_the_cap_and_keeps_rerun_and_menu` を追加した。折りたたみで本文が消えること、`CHEVRON_RIGHT` に変わること、再実行と `⋯` が残ること、キャップ下2隅が `BLOCK_RADIUS` になること、再展開で本文と角が戻ることを確認した。
- `interpreter_error_and_unavailable_lines_have_no_fold_chevron` を追加した。エラー・未接続の1行にシェブロンがないことを確認した。
- 既存の `an_unresolved_interpreter_has_a_quiet_placeholder_without_a_menu` と `an_interpreter_depth_four_fallback_is_plain_text_not_a_link` にシェブロンなしの検証を追加した。深さ4テストは外側のページ埋め込みキャップと混同しないようフォールバック行のサブツリーだけで確認する。
- `an_interpreter_block_has_a_rounded_bottom_body` の展開時本文の下端角丸10pxは維持を確認した。

## 正本モック・ドキュメント

- [screens/interpreter.elyx](../../../mockups/folio-desktop/screens/interpreter.elyx): 結果キャップとメニュー状態の左端に折りたたみシェブロンを追加し、`interpreterCollapsed` 状態（本文なし、4隅角丸10px、シェブロン右、プロバイダ名・種別・再実行・メニューを表示）を追加した。エラー・未接続・実行中の状態にはシェブロンを出さない。
- [design.md](../apps/folio/design.md) §5.5 と [status.md](../apps/folio/status.md) を更新した。
- `elyx normalize -w mockups/folio-desktop/screens/interpreter.elyx` を実行し、全体 `elyx diagnostics` は 0 errors / 0 warnings。`interpreterResult` / `interpreterCollapsed` をレンダリングして確認した。

## スクリーンショット

- `.shots/after/interpreter-fold-expanded.png`（1440×900、展開時: 左にシェブロン、結果本文を表示）
- `.shots/after/interpreter-fold-collapsed.png`（1440×900、折りたたみ時: 本文なし、4隅角丸、再実行と `⋯` を維持）

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui --offline --no-fail-fast`: 348 passed / 1 skipped。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし。
- `nix develop --command cargo fmt --all -- --check`: 差分なし。
- `perl scripts/check-doc-links.pl`: 940 links checked / broken 0。
