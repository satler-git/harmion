# built-in Provider `wiki/links` と Folio 引数パーサ（W-13）（2026-12-30）

状態: 記録
対象: W-13 の built-in Provider 統合（`wiki/links` / `wiki/outline` / `wiki/transclude`）、Folio GUI の汎用 `![provider(args)]` 引数パーサ、ドキュメント同期
最終更新: 2026-12-30
正となる実装: [crates/wiki-core/src/link_graph.rs](../../crates/wiki-core/src/link_graph.rs)、[apps/wiki-server/src/provider.rs](../../apps/wiki-server/src/provider.rs)、[apps/wiki-gui/src/source.rs](../../apps/wiki-gui/src/source.rs)、[apps/wiki-gui/src/folio.rs](../../apps/wiki-gui/src/folio.rs)、[apps/wiki-gui/src/editor_proof/interpreter.rs](../../apps/wiki-gui/src/editor_proof/interpreter.rs)

## 経緯

- roadmap の W-13 は、直リンク・バックリンク・2-hop を1回の呼び出しで取得する built-in Provider `wiki/links` を `wiki/backlinks` の置換として導入し、読取り専用の純粋関数と Content スナップショットを押し込まない Interpreter v2 の Provider 契約に合わせる作業だった。
- サーバ側（W-13a）は `crates/wiki-core` のリンク索引に `query_links` を追加し、`apps/wiki-server` の built-in Provider を `wiki/links` / `wiki/outline` / `wiki/transclude` の3種に統一した。`wiki/links` の manifest には `include` と `limit` を入れ、全 Provider の入力は manifest schema で厳格に検証するようにした。
- クライアント側（W-13b）には、Folio GUI が `![provider(args)]` の引数を `depth: N` だけ解釈するハードコードを持ち、レガシー経路 `legacy_call` も `id` と `depth` だけを送る状態だった。この構成では `wiki/links` の `include` / `limit` を渡せず、構文不正も黙って捨てられていた。

## 決定

- **引数構文**: `args` は空または空白のみなら `{}`、`args.trim()` が `{` で始まり `}` で終わるなら JSON オブジェクトとして解釈する（オブジェクト以外はエラー）。それ以外は `key: value` のカンマ区切り列とし、`[]` / `{}` / `"..."` 内のカンマは区切りにしない。キーは `[a-zA-Z0-9_-]+` で重複不可、値は JSON リテラルまたは裸識別子（配列要素でも同様。例: `include: [backlinks, two_hop]`、`mode: strict`）。キーのみ、値の欠落、閉じ括弧欠落、重複キーなどの構文不正はパースエラーにする。
- **エラー時の UI**: 構文不正時はノードへ RPC を送らず、Interpreter ブロック上に静かな `invalid_input` 表示（見出し「引数が不正です」、詳細に `invalid_input` と短いメッセージ）を出す。接続状態は失敗にしない。
- **`id` の補完**: パース結果に `id` が存在しない場合だけ埋め込み先ページの `owner_id` を補完し、明示された `id` は上書きしない。
- **レガシー経路**: `legacy_call` は `name` に provider 名を入れ、リクエストの `input` オブジェクト全体をトップレベルへ写して `provider_call` に送る。サーバの `provider_call` 受け口は `name` と旧 transport フィールド `args` だけを除き、残りをそのまま manifest 入力として渡すため、`include` / `limit` 等を含む全フィールドが矛盾なく透過される。
- **`wiki/links` の仕様**: `include` は `outgoing` / `backlinks` / `two_hop`（省略時は全部）、`limit` は 1〜200（省略時50）。セクションが上限で切られたら `truncated: true` とし、全体の `partial` を `true` にする。並び順は時刻に依存せず、`outgoing` は対象キー順、`backlinks` はタイトル→Content ID 順、`two_hop` は重み降順→via キー→対象タイトル→対象キー順とする。全3種の Provider は未知キー・型不一致・範囲外を拒否する。
- **テスト**: GUI の旧 `wiki/backlinks` 前提と `depth` 専用パーサ前提のテストを新仕様へ更新し、パーサ単体（空、`limit: 10`、`include: ["backlinks", "two_hop"], limit: 5`、`include: [backlinks]`、JSON 形式、明示 `id`、構文不正各種）、`legacy_call` の全入力透過、構文不正で RPC を送らないこと、`![wiki/links(limit: 1)]` の partial と Markdown 描画、明示 `id` の上書きを追加した。`wiki-lsp` はテスト fixture の provider 名と manifest だけを `wiki/links` に更新し、本番コードは変更していない。

## 変更範囲

- `crates/wiki-core/src/link_graph.rs`: `LinkQuerySection` / `LinkQueryNode` / `LinkQueryHop` / `LinkQueryPage` / `LinkQueryResult` と読み取り専用の `query_links` を追加。時刻非依存の決定論的ソートと `limit` による切り詰めを実装した。
- `apps/wiki-server/src/provider.rs`、`store.rs`、`transclude.rs`、`provider_loop.rs`、`serve.rs`、`auth.rs`、`main.rs`: Provider 名を `wiki/links` / `wiki/outline` / `wiki/transclude` に統一し、`wiki/links` の manifest と入力検証、`LinkQuery*` の JSON / Markdown 表示、`partial` の伝播を実装した。ローカル `provider_call` 受け口は `name` と `args` を除く全入力を透過する。
- `apps/wiki-server/tests/interpreter_v2.rs`、`apps/wiki-server/src/store/tests.rs`: W-13a の Provider と索引の回帰テストを追加した。
- `apps/wiki-gui/src/source.rs`: `parse_interpreter_args` と `interpreter_input` を追加し、`legacy_call` の入力透過を修正した。
- `apps/wiki-gui/src/folio.rs`: 埋め込み評価を汎用パーサへ切り替え、構文不正時はローカルに `invalid_input` 状態を出して RPC を送らないようにした。`copy_active_page_expanded` もパーサ経由にした。
- `apps/wiki-gui/src/editor_proof/interpreter.rs`: `invalid_input` の見出しを追加し、provider 名の例を更新した。
- `apps/wiki-gui/src/source/tests.rs`、`folio/tests/mod.rs`、`editor_proof/tests/mod.rs`、`interpreter_worker.rs`: 新仕様へテストを更新し、上記の回帰テストを追加した。
- `apps/wiki-lsp/src/test_support.rs`、`apps/wiki-lsp/src/tests.rs`: fixture の provider 名と manifest を `wiki/links` に更新した。
- `apps/wiki/README.md`、`docs/apps/folio/requirements.md`、`docs/apps/folio/status.md`、`docs/core/interpreter-memo.md`、`docs/roadmap.md`: built-in Provider 3種、`wiki/links` の仕様、厳格入力検証、GUI の汎用引数パーサを同期し、W-13 を完了にした。新規記録の索引を [docs/README.md](../README.md) へ追加した。

## 検証結果

- `nix develop --command cargo nextest run -p harmion-wiki-core -p harmion-wiki-server -p harmion-wiki-gui -p harmion-wiki-lsp --locked`: 1187 tests run, 1187 passed, 1 skipped。
- `nix develop --command cargo clippy -p harmion-wiki-core -p harmion-wiki-server -p harmion-wiki-gui -p harmion-wiki-lsp --all-targets -- -D warnings`: 成功（警告なし）。
- `nix develop --command cargo fmt --all -- --check`: 成功（差分なし）。
- `perl scripts/check-doc-links.pl`: checked 1022 links in 185 files; broken: 0（終了コード 0）。

## 関連文書

- [status.md](../apps/folio/status.md) — Folio の実装状況
- [requirements.md](../apps/folio/requirements.md) — 解釈と Provider の要件
- [roadmap.md](../roadmap.md) — W-13 の完了
- [apps/wiki/README.md](../../apps/wiki/README.md) — built-in Provider とローカル RPC の説明
