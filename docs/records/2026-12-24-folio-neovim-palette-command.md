# 2026-12-24 コマンドパレットの「Neovim で開く」

状態: 記録 / 対象: Folio Desktop GUI（`apps/wiki-gui`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)

## 実装

- `Ctrl+K` のパレットに `PaletteAction::Neovim` とコマンド行「Neovim で開く」を追加した（アイコン `OPEN_IN_NEW`、ショートカットヒントなし、短い抜粋なし）。
- 表示条件: 空入力では出さない。検索語が `neovim` / `nvim` / `neovide` / `ネオビム` / `ネオヴィム`（ASCII は大小文字区別なし）の**完全一致**のときだけ候補に出す。ホームタブ（`folio:home`）やタブが無い状態では、アクティブなページ Content が無いため出さない。同じ語の完全一致ページがあってもコマンド行を出し、作成行は検索語がこのコマンド系の語なら抑制する（ホームタブ上でも作成行は出さない）。検索結果自体（サーバ検索で同じ語を含むページ）は通常どおり表示する。
- 実行: アクティブタブの `ContentId` とタイトルを取得し、`flush_title_draft` で未確定のタイトルを確定してから `flush_reachable_from` で本文と到達可能な編集可能な埋め込みを flush する。flush が成功した場合だけ、プロセス共有の `FolioCore.editor_opener` を呼ぶ。既定の opener は `neovide::Manager::open(id, title)` をそのまま使い、Neovide の起動・既存 Neovim サーバーへの接続・Neovide ウィンドウの用意・Wiki プラグイン検証・`:WikiOpen <ContentId>` 送信の既存経路を通る。成功時は `close_palette()` でパレットを閉じる。`OpenOutcome.warning`（niri のフォーカス失敗など）と `message` は stderr に記録する。
- 失敗時: 保存に失敗したらパレットを閉じずに「保存できません」を出し、dirty と下書きを保持する。起動に失敗したらパレットを閉じずに「エディタを開けません」を出し、詳細な理由は stderr に出す。どちらも外部エディタは呼ばれず、保存済みデータを壊さない。
- 読み込み: 外部 Neovim 側で保存した内容の取り込みは既存の `Ctrl+R` などの再読込に任せ、常時ポーリング・双方向フォーカス同期・新規の RPC は追加していない。D-51 の任意の副経路のまま。
- `neovide.rs` は [B で旧シェル専用の行同期・ステータス表示・ウィンドウ有無判定を整理](../../apps/wiki-gui/src/neovide.rs)したうえで、起動・接続経路をそのまま使った。`main.rs` に置いていた `neovide` の一時的な `#[allow(dead_code)]` は C で外した。

## テスト

- `palette_neovim_command_only_on_keywords_and_an_active_page`: 空入力・通常検索では出ないこと、`neovim` / `Neovim` / `nvim` / `neovide` / `ネオビム` / `ネオヴィム` でコマンド行が出て作成行が抑制されること、ホームタブではコマンド行が出ず作成行も抑制されることを確認する。
- `palette_neovim_flushes_a_dirty_page_before_opening_and_closes`: dirty なページを実行すると先に保存され、保存後に元の `ContentId` とタイトルで opener が呼ばれ、成功でパレットが閉じることを確認する。
- `palette_neovim_keeps_the_palette_open_when_save_or_launch_fails`: 保存失敗では opener を呼ばずパレットを開いたまま「保存できません」を出し dirty を保持すること、保存成功・起動失敗ではパレットを開いたまま「エディタを開けません」を出すことを確認する。
- テストは `FolioCore.editor_opener` をプローブに差し替えるため、実 Neovide や Neovim を起動しない。

## ドキュメント・出力

- [design.md](../apps/folio/design.md) §1 に外部 Neovim 副経路の実装メモを追加し、§7 にコマンドの表示条件・実行・失敗時の規則を追記した。
- [status.md](../apps/folio/status.md) の概要・表・Folio 実装一覧・W-11 行・履歴を更新した。
- スクリーンショット: `.shots/after/palette-neovim.png`（1440×900。`neovim` を入力したパレットに「Neovim で開く」が1行表示され、作成行が無い状態）。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: GUI 347 passed / 1 skipped（1件は実 Neovide を開く）、server 91 passed。合計 438 passed / 1 skipped。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし。
- `nix develop --command cargo fmt --all -- --check`: 差分なし。
- `elyx diagnostics`: 0 errors / 0 warnings（この変更では `.elyx` を変更していない）。
- `perl scripts/check-doc-links.pl`: 944 links checked / broken 0。
