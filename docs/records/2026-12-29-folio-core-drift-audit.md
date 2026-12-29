# Folio 文書セマンティクスの core 境界ドリフト棚卸し（2026-12-29）

状態: 記録
対象: `wiki-core` / `folio-ffi` / `wiki-server` / `wiki-gui` / `android/folio` の文書セマンティクス
最終更新: 2026-12-29
正となる実装: [crates/wiki-core](../../crates/wiki-core)、[crates/folio-ffi](../../crates/folio-ffi)、[apps/wiki-server](../../apps/wiki-server)、[apps/wiki-gui](../../apps/wiki-gui)、[android/folio](../../android/folio)

## 対象と結果

2026-12-29 時点の実コードを対象に、Folio の文書セマンティクスが `wiki-core` に集約されているか、Desktop / server / Android で同じ意味論になっているかを棚卸しした。リンク解析・解決・2-hop、編集補助、表、デイリー、テンプレート、collection、検索、FFI の寿命管理を確認した。

この棚卸しでは D18 / D2 / D5 / D7 / D8 / D9〜D11 / D12 / D13 を解消し、次の 10 項目を実装済みとした。残りは「中核」「二重実装・整理」「補記」に分けて記録する。

UI のレイアウト、リンクパネルの抜粋行数、表ツールバーの操作範囲などは意図的なプラットフォーム差としてドリフトに数えない。ここで問題にするのは、同じ文書入力に対する解決・抽出・正規化・保存の意味論がずれる箇所である。

## 解消済み（10 項目）

| ID | 解消内容 | 実装・根拠 |
|---|---|---|
| **D18** | FFI の `LinkGraph` ハンドルを `uniffi::Object` 化し、8 本上限の生存ハンドル LRU 削除を廃止した。Android の `LinkIndex` は `LinkGraphHandle` を直接保持し、UniFFI の Cleaner に解放を任せる。 | [crates/folio-ffi/src/lib.rs](../../crates/folio-ffi/src/lib.rs)、[Page.kt](../../android/folio/src/main/java/org/harmion/folio/Page.kt)、[ffi_ops_tests.rs](../../crates/folio-ffi/src/ffi_ops_tests.rs)（10 本を同時保持しても解決可能なテスト） |
| **D2** | `LinkGraph::new` で `link.embed` をリンク辺から除外した。`![[...]]` は直リンク、バックリンク、2-hop に混入しない。 | [crates/wiki-core/src/link_graph.rs](../../crates/wiki-core/src/link_graph.rs)、[LinkIndexTest.kt](../../android/folio/src/test/java/org/harmion/folio/LinkIndexTest.kt) |
| **D5** | Android の 2-hop 表示で `missing:<title>` の via / 到達先を破棄しないようにした。`LinkGroup` は `LinkTarget` を保持し、未作成ノードはタップで作成できる仮想行として表示する。 | [Links.kt](../../android/folio/src/main/java/org/harmion/folio/Links.kt)、[LinkPanel.kt](../../android/folio/src/main/java/org/harmion/folio/LinkPanel.kt)、[LinksTest.kt](../../android/folio/src/test/java/org/harmion/folio/LinksTest.kt) |
| **D7** | Android の `[[` 補完を FFI の `link_completion` / `apply_link_completion` / `rank_link_candidates` に接続した。Kotlin の独自 trigger / patch / ranking を削除し、コードフェンス・インラインコード内では候補を出さず、`[[Target\|alias]]` の補完で alias を保持する。 | [crates/folio-ffi/src/lib.rs](../../crates/folio-ffi/src/lib.rs)、[Completion.kt](../../android/folio/src/main/java/org/harmion/folio/Completion.kt)、[FolioEditorToolbar.kt](../../android/folio/src/main/java/org/harmion/folio/FolioEditorToolbar.kt)、[CompletionTest.kt](../../android/folio/src/test/java/org/harmion/folio/CompletionTest.kt) |
| **D8** | Android のページリネームで、参照ページの `[[旧タイトル]]` / `![[旧タイトル]]` を `rewrite_title_links` により一括置換して保存する。`[[id:...]]` とコード内は維持し、競合・保存失敗・保留ドラフトは上書きせず失敗を記録する。 | [crates/folio-ffi/src/lib.rs](../../crates/folio-ffi/src/lib.rs)、[FolioPages.kt](../../android/folio/src/main/java/org/harmion/folio/FolioPages.kt)、[RenameLinksTest.kt](../../android/folio/src/test/java/org/harmion/folio/RenameLinksTest.kt) |
| **D9** | Android のデイリー開始時刻を設定 Content の `user.daily-day-start-hour` から読み、core の `daily_start_hour` / `daily_date_for_time` で計算するようにした。`openDaily`、検索の今日カード、Home のデイリーカードに適用する。 | [crates/folio-ffi/src/lib.rs](../../crates/folio-ffi/src/lib.rs)、[SaveRulesDaily.kt](../../android/folio/src/main/java/org/harmion/folio/SaveRulesDaily.kt)、[FolioNavigation.kt](../../android/folio/src/main/java/org/harmion/folio/FolioNavigation.kt)、[FolioSearchScreen.kt](../../android/folio/src/main/java/org/harmion/folio/FolioSearchScreen.kt)、[FolioHomeScreens.kt](../../android/folio/src/main/java/org/harmion/folio/FolioHomeScreens.kt) |
| **D10** | Android の `findDailyPage` 独自フォールバックを core の `daily_priority_match` に置き換えた。別日の `wiki.date` や非 daily の `period` をタイトル一致だけで再利用しない。 | [crates/folio-ffi/src/lib.rs](../../crates/folio-ffi/src/lib.rs)、[SaveRulesDaily.kt](../../android/folio/src/main/java/org/harmion/folio/SaveRulesDaily.kt)、[SaveRulesDailyTest.kt](../../android/folio/src/test/java/org/harmion/folio/SaveRulesDailyTest.kt) |
| **D11** | Android のデイリー生成で `parse_template` を使い、frontmatter を本文から分離して `user.*` を新ページ属性へコピーするようにした。`render_template` に実時刻 `now` を渡し、`{now}` を Desktop と揃える。 | [crates/folio-ffi/src/lib.rs](../../crates/folio-ffi/src/lib.rs)、[Template.kt](../../android/folio/src/main/java/org/harmion/folio/Template.kt)、[FolioNavigation.kt](../../android/folio/src/main/java/org/harmion/folio/FolioNavigation.kt)、[TemplateTest.kt](../../android/folio/src/test/java/org/harmion/folio/TemplateTest.kt) |
| **D12** | `!{{ query }}` の結果に `folio-settings` を含めず、Content ID 順・祖先除外・100 件上限を core の `select_collection` で適用するようにした。超過件数は「他 N 件」として表示する。 | [crates/folio-ffi/src/lib.rs](../../crates/folio-ffi/src/lib.rs)、[FolioContentReads.kt](../../android/folio/src/main/java/org/harmion/folio/FolioContentReads.kt)、[CollectionEmbed.kt](../../android/folio/src/main/java/org/harmion/folio/CollectionEmbed.kt)、[CollectionSelectionTest.kt](../../android/folio/src/test/java/org/harmion/folio/CollectionSelectionTest.kt) |
| **D13** | `wiki-server` の検索対象を `wiki.title` / `wiki.aliases` / `wiki.name` / `wiki.format` / `wiki.language` / 本文の順に揃え、旧 `wiki.tags` の検索を外した。 | [apps/wiki-server/src/backend.rs](../../apps/wiki-server/src/backend.rs) |

## 残件（未解消ドリフト）

### 中核

- **D3（別名・bare 64hex ID 解決）**: [link_graph.rs](../../crates/wiki-core/src/link_graph.rs) の `PageRef` はまだ `id` / `title` / `updated_at` のみで、alias を持たない。server の `LinkResolver` は `wiki.aliases` と bare 64hex Content ID を解決するが、`LinkGraph` と Android の `Page` は別名を運べない。`[[別名]]` が Desktop では解決し、Android では未作成リンクになり得る。
- **D4（`content_type` による page / snippet / attachment の区別）**: Android の `Page` は `content_type` を持たず、`kind=wiki` の購読結果を同じ `Page` として扱う。`LinkGraph` にも content type がないため、ページ限定のリンク解決や Home / 一覧の page フィルタを core と共有できない。
- **D6（同名リンク候補の作成順 D-58）**: Android の `Page` に `created_at` がなく、候補は `pagesWithTitle` のリスト順（更新時刻降順の索引）になる。Desktop の「作成が古い順、同値は Content ID 昇順」と一致していない。

### 二重実装・整理

- **D1（`LinkIndex` / `LinkGraph` / `LinkView` の正本一本化）**: 2-hop の本体は core の `undirected_two_hop` に統一され、D2 で埋め込み辺も揃った。ただし `wiki-core` の `LinkIndex`、`LinkGraph`、server の `LinkView` / `LinkResolver` は依然として併存し、alias 解決と辺の構築規則が完全には一致しない。
- **D14（タイトル一致判定の統一）**: Android の `titlesMatch` は NFKC + lowercase、Desktop の完全一致ページ判定は exact で、検索の作成行やデイリー再利用の判定に差が残る。
- **D15（表構造編集の FFI 移行）**: core に `table_edit` があるが、FFI には構造編集 API がなく、Android の `TableEdit.kt` は末尾追加・末尾削除を独自実装している。
- **D16（タスク切替の FFI 移行）**: core に `task_item_at` / `toggle_task_at` / `toggle_task` があるが FFI 未公開で、Android の `Outliner.kt` は正規表現で独自実装している。
- **D17（Desktop の `is_visible_property` 利用）**: Android は core の `is_visible_property` を使うが、Desktop は `namespace == "user"` を複数箇所に直書きしている。

### 補記

- **D9 の深夜切替タイマー**: Android の `dailyToday` は再コンポジション時・操作時に計算する。Desktop のように開始時刻ちょうどに画面の今日表示を更新するタイマーは未実装。
- **D8 の失敗詳細 UI**: リンク一括更新の失敗は既存の `saveFailed` とログに集約している。専用の「N ページを更新できませんでした」表示はない。
- **D18 の明示 `close()`**: `LinkGraphHandle` は UniFFI の Cleaner に解放を任せている。多数の索引を短時間に作る経路でメモリ滞留が問題になる場合は、Kotlin 側の明示 `close()` 運用を検討する。

## 検証

2026-12-29 の修正時に以下を実行した。

- `cargo nextest run -p harmion-wiki-core -p harmion-folio-ffi -p harmion-wiki-server`
  - 406 passed / 0 failed / 0 skipped
- `cargo clippy -p harmion-wiki-core -p harmion-folio-ffi -p harmion-wiki-server --all-targets -- -D warnings`
  - 成功
- `cargo fmt -p harmion-wiki-core -p harmion-folio-ffi -p harmion-wiki-server -- --check`
  - 成功
- Android `:folio:compileDebugKotlin`
  - 成功
- Android `:folio:testDebugUnitTest`
  - 330 tests / 0 failures / 0 errors / 0 skipped

実機・エミュレータでの instrumentation test と、実ノード接続下での D8 競合・D9 設定 Content 同期・D12 大量 collection 表示は未検証。

## 関連文書

- [core-boundary.md](../apps/folio/core-boundary.md) — core と Kotlin の責務境界
- [status.md](../apps/folio/status.md) — Folio の実装状況

## 第 2 バッチ解消（D3 / D4 / D6 / D1 / D14 / D15 / D16 / D17）

2026-12-29 に、上の棚卸しで残っていた未解消ドリフト 8 項目を第 2 バッチとして解消した。既存の記録はそのまま残し、ここに解消内容・根拠ファイル・検証結果を追記する。

### 解消内容

| ID | 解消内容 | 実装・根拠 |
|---|---|---|
| **D3** | `PageRef` に `aliases` を追加し、`LinkGraph` / `LinkResolver` が `wiki.aliases` と bare 64hex Content ID を解決するようにした。解決順は `id:` → bare 64hex → page の完全一致タイトル → page の完全一致別名で、曖昧なタイトル・別名は解決しない。FFI の `PageRef` と Android の `Page` が `wiki.aliases` を保持して `LinkGraphHandle` へ渡す。 | [link_graph.rs](../../crates/wiki-core/src/link_graph.rs)、[lib.rs](../../crates/wiki-core/src/lib.rs)、[folio-ffi/lib.rs](../../crates/folio-ffi/src/lib.rs)、[Page.kt](../../android/folio/src/main/java/org/harmion/folio/Page.kt)、[LinkIndexTest.kt](../../android/folio/src/test/java/org/harmion/folio/LinkIndexTest.kt)、[ffi_ops_tests.rs](../../crates/folio-ffi/src/ffi_ops_tests.rs)、[store/tests.rs](../../apps/wiki-server/src/store/tests.rs) |
| **D4** | `PageRef` / `Page` に `content_type` を追加した。ページのタイトル・別名索引は `type=page` のみを含み、`snippet` / `attachment` は ID 参照でのみ解決する。Android の Home・一覧・補完候補・検索の作成行は page フィルタを通し、`folio-settings` も通常ページ一覧とタイトル解決から除く。server の `LinkResolver` / `LinkView` も core の絞り込みを使う。 | [link_graph.rs](../../crates/wiki-core/src/link_graph.rs)、[transclude.rs](../../apps/wiki-server/src/transclude.rs)、[Page.kt](../../android/folio/src/main/java/org/harmion/folio/Page.kt)、[FolioHomeScreens.kt](../../android/folio/src/main/java/org/harmion/folio/FolioHomeScreens.kt)、[Completion.kt](../../android/folio/src/main/java/org/harmion/folio/Completion.kt)、[Search.kt](../../android/folio/src/main/java/org/harmion/folio/Search.kt)、[PageTimeTest.kt](../../android/folio/src/test/java/org/harmion/folio/PageTimeTest.kt)、[LinkIndexTest.kt](../../android/folio/src/test/java/org/harmion/folio/LinkIndexTest.kt) |
| **D6** | `PageRef` / `Page` に `created_at` を追加した（ノード応答のトップレベル `created_at` の文字列・数値と `wiki.created_at` のフォールバックを取り込む）。同名リンク候補は `wiki-core` の比較規則で `created_at` 昇順、同値・欠落は Content ID 昇順に並べる。FFI の `title_candidates` / `pages_with_title` と Android の `pagesWithTitle` / `candidates`、Desktop の同名ダイアログが同じ順序を使う。server の `Summary` にも `created_at` を載せた。 | [link_graph.rs](../../crates/wiki-core/src/link_graph.rs)、[folio-ffi/lib.rs](../../crates/folio-ffi/src/lib.rs)、[Page.kt](../../android/folio/src/main/java/org/harmion/folio/Page.kt)、[Links.kt](../../android/folio/src/main/java/org/harmion/folio/Links.kt)、[folio.rs](../../apps/wiki-gui/src/folio.rs)、[source.rs](../../apps/wiki-gui/src/source.rs)、[model.rs](../../apps/wiki-server/src/model.rs)、[LinkIndexTest.kt](../../android/folio/src/test/java/org/harmion/folio/LinkIndexTest.kt)、[LinkSelectionTest.kt](../../android/folio/src/test/java/org/harmion/folio/LinkSelectionTest.kt)、[model.rs tests](../../apps/wiki-server/src/model.rs) |
| **D1** | `wiki-core` の `LinkIndex` を `LinkGraph` への委譲ラッパーにし、server の `LinkResolver` / `LinkView` も core の `LinkResolver` / `LinkGraph` へ委譲した。解決（タイトル・別名・`id:`・bare 64hex・曖昧性）、辺構築（`content_type` と埋め込み除外 D2）、無向 2-hop（`missing:` 保持 D5）は `wiki-core` の単一実装になった。server と core が同一入力で同じ直リンク・バックリンク・2-hop を返す回帰テストを追加した。 | [link_graph.rs](../../crates/wiki-core/src/link_graph.rs)、[lib.rs](../../crates/wiki-core/src/lib.rs)、[transclude.rs](../../apps/wiki-server/src/transclude.rs)、[store/tests.rs](../../apps/wiki-server/src/store/tests.rs)、[LinkIndexTest.kt](../../android/folio/src/test/java/org/harmion/folio/LinkIndexTest.kt) |
| **D14** | Android `Page.kt` の NFKC + lowercase のタイトル一致を廃止し、`titlesMatch` を exact の完全一致にした。検索画面の作成行判定、既存検索結果の判定、リンクの診断表示も exact 基準に揃えた。本文・タイトル検索の正規化・部分一致・ランキング（`wiki-core::search`）は変更していない。 | [Page.kt](../../android/folio/src/main/java/org/harmion/folio/Page.kt)、[Search.kt](../../android/folio/src/main/java/org/harmion/folio/Search.kt)、[FolioNavigation.kt](../../android/folio/src/main/java/org/harmion/folio/FolioNavigation.kt)、[LinkTrace.kt](../../android/folio/src/main/java/org/harmion/folio/LinkTrace.kt)、[PageTitleTest.kt](../../android/folio/src/test/java/org/harmion/folio/PageTitleTest.kt)、[SearchTest.kt](../../android/folio/src/test/java/org/harmion/folio/SearchTest.kt) |
| **D15** | `table_edit` の構造編集（行・列の追加／削除、セル更新）を `folio-ffi` に `edit_table` / `insert_table_row` / `delete_table_row` / `insert_table_column` / `delete_table_column` / `update_table_cell` として公開した。Android `TableEdit.kt` の行列の独自実装を削除し、エディタのツールバー操作を FFI 経由の正規形編集へ置き換えた。日本語セルを含む FFI と Android の回帰テストを追加した。 | [folio-ffi/lib.rs](../../crates/folio-ffi/src/lib.rs)、[TableEdit.kt](../../android/folio/src/main/java/org/harmion/folio/TableEdit.kt)、[FolioEditorScreen.kt](../../android/folio/src/main/java/org/harmion/folio/FolioEditorScreen.kt)、[ffi_ops_tests.rs](../../crates/folio-ffi/src/ffi_ops_tests.rs)、[TableEditTest.kt](../../android/folio/src/test/java/org/harmion/folio/TableEditTest.kt) |
| **D16** | `list_controls` の `task_item_at` / `toggle_task_at` / `toggle_task` を UTF-16 オフセット変換込みで `folio-ffi` に公開した。Android `Outliner.kt` の正規表現による独自タスク切替を削除し、`toggleTaskText` / `toggleTaskAt` を FFI ラッパーにした。コード・表・埋め込み内の保護、日本語行、インデント、非タスク行、選択範囲維持の回帰テストを追加した。 | [folio-ffi/lib.rs](../../crates/folio-ffi/src/lib.rs)、[Outliner.kt](../../android/folio/src/main/java/org/harmion/folio/Outliner.kt)、[EditorTextRun.kt](../../android/folio/src/main/java/org/harmion/folio/EditorTextRun.kt)、[ffi_ops_tests.rs](../../crates/folio-ffi/src/ffi_ops_tests.rs)、[OutlinerTest.kt](../../android/folio/src/test/java/org/harmion/folio/OutlinerTest.kt)、[ListControlsTest.kt](../../android/folio/src/test/java/org/harmion/folio/ListControlsTest.kt) |
| **D17** | `apps/wiki-gui` に直書きされていた `namespace == "user"` のプロパティ可視性判定をすべて `wiki_core::is_visible_property` 呼び出しへ置き換えた。UI レイアウトと見た目は変更していない。`apps/wiki-gui` に直書き判定が残っていないことを確認し、関連テストを通した。 | [folio.rs](../../apps/wiki-gui/src/folio.rs) |

### 検証（第 2 バッチ）

- `nix develop --command cargo nextest run -p harmion-wiki-core -p harmion-folio-ffi -p harmion-wiki-server -p harmion-wiki-gui`
  - 1082 passed / 0 failed / 1 skipped（4 crates 合計、6 binaries）
- `nix develop --command cargo clippy -p harmion-wiki-core -p harmion-folio-ffi -p harmion-wiki-server -p harmion-wiki-gui --all-targets -- -D warnings`
  - 成功
- `nix develop --command cargo fmt --all -- --check`
  - 成功
- `nix develop .#android --command gradle -p android :folio:testDebugUnitTest`
  - 348 tests / 0 failures / 0 errors / 0 skipped
- `perl scripts/check-doc-links.pl`
  - 成功

### 残件（第 2 バッチ後）

未解消ドリフト（中核・二重実装・整理）は 0 件。以下は意味論のずれではなく補記として残る事項である。

- **D9 の深夜切替タイマー**: Android の `dailyToday` は再コンポジション時・操作時に計算する。Desktop のように開始時刻ちょうどに画面の今日表示を更新するタイマーは未実装。
- **D8 の失敗詳細 UI**: リンク一括更新の失敗は既存の `saveFailed` とログに集約している。専用の「N ページを更新できませんでした」表示はない。
- **D18 の明示 `close()`**: `LinkGraphHandle` は UniFFI の Cleaner に解放を任せている。多数の索引を短時間に作る経路でメモリ滞留が問題になる場合は、Kotlin 側の明示 `close()` 運用を検討する。
- **未検証の結合環境**: instrumentation test と実ノード接続下での D8 競合・D9 設定 Content 同期・D12 大量 collection 表示は引き続き未検証。
