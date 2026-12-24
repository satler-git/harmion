# 2026-12-24 パレットの作成行併記とページコピー2種

状態: 記録 / 対象: Folio Desktop GUI（`apps/wiki-gui`） / 最終更新: 2026-12-24
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)、[design.md](../apps/folio/design.md)、[status.md](../apps/folio/status.md)

## 作成行のルール変更

- これまで「設定」「ホーム」「Neovim」などのコマンド語では作成行を抑制していたが、コマンド語でも**その語の完全一致ページが存在しないときは「『X』を作る（`Ctrl+Enter`）」を併せて表示**するよう変更した。
- 作成行を出さないのは、入力語と完全一致するページ（`Summary::is_page()`）が既に存在するときだけ。コマンド行自体は完全一致ページがあっても表示する。
- 対象は設定・ホーム・Neovim・新しく追加したコピー2種のすべて。空入力と見出しジャンプには作成行を出さない。
- 既存テスト（設定・ホーム・Neovim）をコマンド行と作成行が併記される期待へ更新し、設定ページを作成した後の再検索でコマンド行・完全一致ページが残り作成行だけが消えることも確認した。

## ページコピー2種

- 追加したコマンド: 「そのままコピー」（`PaletteAction::CopyPlain`）と「展開してコピー」（`PaletteAction::CopyExpanded`）。どちらも `CONTENT_COPY` アイコン、ショートカットヒントなし。
- 表示条件: 空入力では出さない。`コピー` / `copy` / `展開` / `expand` / `plain` / `markdown` / `md` / `raw` / `そのまま` / `そのままコピー` / `展開して` / `展開してコピー` / `expanded` / `ソース` / `source`（ASCII は大小文字区別なし）の**完全一致**検索で、ホームタブ以外のアクティブページがあるときだけ、2行を同時に出す。ホームタブや未選択時は出さない。上記1のルールに従い、完全一致ページが無ければ作成行も併せて出す。
- **そのままコピー**: アクティブページの `DocumentBuffer.text` をそのまま（未保存の編集と wiki 構文を含む）クリップボードへ入れ、パレットを閉じる。保存・flush はしない。バッファが無いときはパレット内に「ページを読み込めません」を出して閉じない。
- **展開してコピー**: `WikiSource::provider_call("wiki/transclude", id, "depth: 3")` を呼び、サーバの既存 transclusion（深さ3、循環と未解決は安全な `<!-- transclude ... -->` コメント、snippet フェンスはコードフェンスへ）の `display` を得る。続いて `harmion_wiki_core::parse_links` の非埋め込みリンクを次のように表示名へ書き換えてクリップボードへ入れ、パレットを閉じる。
  - `[[id:<hex>|表示名]]` → 表示名（保存されたラベル）
  - ラベルなしの `[[id:<hex>]]` → 現在のタイトル（summaries と開いているバッファの保存済みタイトル。開いているバッファを優先）
  - `[[タイトル|表示名]]` → 表示名
  - `[[タイトル]]` → タイトル（`#fragment` は表示名から外す）
  - ラベルなしでタイトルが引けない ID は書き換えず残す。コードフェンス内のリンクは `parse_links` が除外する。
  - 展開 RPC に失敗したらパレットを閉じず「展開できません」を出す（クリップボードには入れない）。
  - 展開はサーバの保存済み本文を対象とし、未保存の下書きは含まない（raw コピーとの違い）。サーバの transclude ロジックをそのまま再利用するため、深さ上限・循環・未解決・snippet の扱いは既存の export/transclude と同じ。

## テスト

- 追加: `palette_copy_commands_are_paired_search_only_and_carry_the_create_row`（キーワードで2行＋作成行、通常検索では非表示、ホームタブでは非表示・作成行は残る）。
- 追加: `palette_copy_plain_copies_the_current_buffer_verbatim_without_saving`（dirty な現在バッファの内容がそのままクリップボードへ入り、保存されない）。
- 追加: `palette_copy_expanded_uses_transclude_and_resolves_internal_links`（`wiki/transclude` を `depth: 3` で呼び、ラベル・現在タイトル・タイトルリンクが表示名へ書き換わり、循環コメントが保持される）。
- 追加: `palette_copy_expanded_reports_a_transclude_failure_and_stays_open`（失敗時に「展開できません」、パレットを閉じない、クリップボードへ入れない）。
- 更新: 設定・ホーム・Neovim の既存パレットテストを、コマンド行と作成行の併記および完全一致ページでの作成行非表示に合わせた。

## ドキュメント・出力

- [design.md](../apps/folio/design.md) §7 に作成行の新ルールとコピー2種の規則・実装メモを追記。
- [status.md](../apps/folio/status.md) の概要・表・Folio 実装一覧・履歴を更新。
- スクリーンショット: `.shots/after/palette-command-create.png`（`設定` でコマンド行と「『設定』を作る」が併記）、`.shots/after/palette-copy-commands.png`（`コピー` で「そのままコピー」「展開してコピー」と「『コピー』を作る」が表示）。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: GUI 351 passed / 1 skipped、server 91 passed。合計 442 passed / 1 skipped。
- `nix develop --command cargo clippy -p harmion-wiki-gui --offline --all-targets`: warning なし。
- `nix develop --command cargo fmt --all -- --check`: 差分なし。
- `elyx diagnostics`: 0 errors / 0 warnings（この変更では `.elyx` を変更していない）。
- `perl scripts/check-doc-links.pl`: 946 links checked / broken 0。
