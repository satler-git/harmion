# Folio document semantics の置き場所

状態: 設計
対象: Folio（Android・Desktop・Neovim・LSP）の文書セマンティクス
最終更新: 2026-12-29
正となる実装: [crates/wiki-core](../../../crates/wiki-core)、[crates/folio-ffi](../../../crates/folio-ffi)、[android/folio](../../../android/folio)

## 1. 結論

文書コアは [crates/wiki-core](../../../crates/wiki-core)。Folio 専用の FFI は [crates/folio-ffi](../../../crates/folio-ffi)（`libfolio_core`、UniFFI）で、Android の Folio だけが使う。データプレーンの [crates/client-ffi](../../../crates/client-ffi) は文書解析を持たない。

2026-12-01 にこの分離を実施した。以前は `client-ffi` が `wiki-core` に依存し、Mote を含む SDK 利用アプリに文書パーサーを配っていた。

2026-12-01 にブロック解析、インライン span、リンク抽出と索引、編集操作、アウトライン、セグメント分割、補完、検索、表、デイリー/テンプレートを core へ移した。`CodeBlock.kt` のフェンス判定も、2026-12-29 時点では `wiki-core` の `isFenceLine` / `codeFenceBody` を呼ぶ。`Completion.kt` は補完の trigger / patch / ranking を FFI 経由に、`SaveRulesDaily.kt` はデイリーの開始時刻・優先順位を FFI 経由にしている。

2026-12-29 の棚卸しでは D18 / D2 / D5 / D7 / D8 / D9〜D11 / D12 / D13 を解消した。現在 Kotlin に残る文書セマンティクスは、同名リンク候補の作成順（D6）、タイトル一致判定（D14）、表の構造編集（D15）、タスク切替（D16）、リンクの別名・bare ID 解決（D3）、content type による page / snippet / attachment の区別（D4）などである。詳細と残件は [2026-12-29 の棚卸し記録](../../records/2026-12-29-folio-core-drift-audit.md)。

したがって境界は **「文書セマンティクスは core、Kotlin は表示・操作・状態だけ」** とする。以下は現状の棚卸しと移行案。

## 2. いま core にあるもの

| セマンティクス | 実装 | Android からの利用 |
|---|---|---|
| ブロック分割（見出し・段落・引用の結合・箇条書き・コード・表・埋め込み） | [document.rs](../../../crates/wiki-core/src/document.rs) | `FolioDocuments.parse` → UniFFI → `Document` / `Block` |
| `!` フェンスの preset / kinds / 正規形 | [lib.rs](../../../crates/wiki-core/src/lib.rs) | 間接（`Document` の Embed） |
| インライン Markdown の span（太字・斜体・コード・リンク・記号） | [inline.rs](../../../crates/wiki-core/src/inline.rs) | `FolioDocuments.inlineSpans` → `InlineSpan` |
| `[[...]]` / `![[...]]` の抽出（フェンス・インラインコードを除く） | `parse_links` | `FolioDocuments.parseLinks` / `sourceLinks` |
| 引用・箇条書き・インデント・リスト継続・行頭 Backspace | [edits.rs](../../../crates/wiki-core/src/edits.rs) | `FolioDocuments.toggleBullet` など |
| リンク索引・タイトル/id/曖昧性・backlink・2-hop | [link_graph.rs](../../../crates/wiki-core/src/link_graph.rs) | FFI の `LinkGraphHandle` を `LinkIndex` が保持し、backlink / 2-hop を core から取る |
| collection の条件・結果順 | [collection.rs](../../../crates/wiki-core/src/collection.rs) | ブロックの条件を Query／Subscribe に渡し、Core が返した ID 順で描く |
| アウトライン項目・折りたたみ・上下移動 | [outline_edit.rs](../../../crates/wiki-core/src/outline_edit.rs) | `OutlineEdit` ラッパー |
| エディタのセグメント分割・組み立て | [editor.rs](../../../crates/wiki-core/src/editor.rs) | `EditorDocument` ラッパー |
| 見出し・リンク補完・コードブロック挿入 | [completion.rs](../../../crates/wiki-core/src/completion.rs) | `Completion` ラッパー |
| 検索の正規化・plain text・抜粋 | [search.rs](../../../crates/wiki-core/src/search.rs) | `Search` ラッパー |
| 表セルの書き戻し・正規形 | [table.rs](../../../crates/wiki-core/src/table.rs) | `TableEdit` ラッパー |
| デイリーの日付・テンプレート変数 | [daily.rs](../../../crates/wiki-core/src/daily.rs) | `PageChrome` / `Template` |
| テンプレート frontmatter の user.* | [template.rs](../../../crates/wiki-core/src/template.rs) | `createFromTemplate` |
| 見出し一覧 | `outline` | **使っていない**（Kotlin は別実装） |
| canonical fence / snippet 抽出 | `canonical_block` など | 間接 |

Folio の FFI は [crates/folio-ffi](../../../crates/folio-ffi) の UniFFI（文書解析・span・リンク・編集・索引・補完・検索・表・デイリー・テンプレート）。`Document` / `Block` は UniFFI の record / enum で、オフセットは UTF-16 に変換して返す。データプレーンの FFI は JNI + JSON のまま。

## 3. いま Kotlin にあるもの

2026-12-29 時点で、`Completion.kt` は `linkCompletion` / `applyLinkCompletion` / `rankLinkCandidates` の FFI ラッパー、`SaveRulesDaily.kt` は `dailyStartHour` / `dailyToday` / `dailyPriorityMatch` の FFI ラッパーになり、独自の trigger / patch / ranking / 優先順位フォールバックは削除した。残っているのは次のとおり。

| セマンティクス | 実装 | 備考 |
|---|---|---|
| 同名リンク候補の作成順 | `Links.kt` / `Page.kt` | `created_at` がなく、D-58 の「作成が古い順」は未実装（D6） |
| タイトル一致判定 | `Page.kt` の `titlesMatch` | NFKC + lowercase。Desktop の exact 判定と不統一（D14） |
| 表の構造編集 | `TableEdit.kt` | `wiki-core` の `table_edit` は FFI 未公開で、Android は末尾追加・削除を独自実装（D15） |
| タスク切替 | `Outliner.kt` | `wiki-core` のタスク切替は FFI 未公開で、正規表現により独自実装（D16） |
| リンクの別名・bare ID 解決 | `PageRef` / `LinkGraph` / `Page.kt` | aliases と bare 64hex Content ID の解決が未統一（D3） |
| page / snippet / attachment の区別 | `Page.kt` / `LinkGraph` | `content_type` がなく、購読した `kind=wiki` を同じ `Page` として扱う（D4） |

## 4. ずれとして現れているもの

- **引用の結合**: core の `document.rs` は連続する `>` 行を 1 つの `Quote` に結合する（テスト `consecutive_quote_lines_merge`）。読み面は 1 本の左バーで描く。エディタは行ごとに編集するため、各行の `>` を隠し、連続する行グループに 1 本の 3dp バーを `EditorTextRun` の `drawBehind` で描く（2026-12-01）。カーソル行は `>` を出す。行グループの判定は描画用の行スキャンで、core の `Quote` は読み面の正本として残る。
- **`![[...]]`**: core は行全体なら `Embed::Page`、インラインならリンクとして扱う。エディタは再解析まで `[[...]]` の装飾として扱い、タップはページ遷移になる。2026-12-01 に「入力停止後に再解析」で緩和したが、判定は Kotlin。
- **リンク**: 抽出と、タイトル・id 正規形・同名曖昧性・backlink・2-hop の解決を 2026-12-01 に core へ移した（[link_graph.rs](../../../crates/wiki-core/src/link_graph.rs)）。2026-12-29 に Android の埋め込み除外（D2）、2-hop の未作成ノード保持（D5）、補完の FFI 接続（D7）、リネーム時のリンク置換（D8）を解消した。別名・bare ID 解決（D3）、content type（D4）、同名候補順（D6）は残る。
- **デイリー**: 2026-12-01 に `wiki.period` を種類、`wiki.template` をテンプレートの Content ID とする契約に変えた。`daily.rs` が `period` を優先し、旧 `template=daily` も読む。`template_id` は廃止。2026-12-29 に Android の開始時刻・優先順位・テンプレート frontmatter / now を core / FFI に統一した（D9〜D11）。開始時刻での画面自動更新タイマーは未実装。
- **プロパティ**: `user.*` だけを出す規則は core の `is_visible_property`。Android は core を使うが、Desktop は `namespace == "user"` を直書きしている（D17）。テンプレートだけ frontmatter の `user.*` を新規ページへコピーする（本文の frontmatter は解析しない）。

## 5. 目標とする境界

**core（Rust）: テキスト → セマンティクス。** UI に依存しない。
- ブロック／インラインの解析（オフセット付き）
- リンクの抽出・正規化・索引・タイトル／別名／id 解決、同名の曖昧性
- エディタ操作（引用・箇条書き・見出し・インデント・項目移動・リスト継続・コードフェンス挿入）
- エディタのセグメント分割（text / widget の範囲）
- 表のセル書き戻し規則
- 期間ノート（daily/weekly/…）とテンプレートの意味・変数置換・検証
- プロパティの可視性（`user.*` だけ出す等）と型
- 本文の正規化
- 検索用のプレーンテキストと抜粋

**Kotlin（UI）: セマンティクスを描く・操作する。**
- Compose のレイアウト、文字の装飾、ジェスチャ、IME、フォーカス、スクロール
- ダイアログ、ナビゲーション、状態管理、SDK 接続
- core が返した範囲・種別を SpanStyle / widget に写すだけ

**FFI**: 文書セマンティクスは `crates/folio-ffi` の UniFFI に置く。データプレーンの `crates/client-ffi` には文書の型も関数も足さない。Kotlin 側は生成された `org.harmion.folio.core` を使い、画面のモデルへ写す。

## 6. 移行の順序

1. **本文の正規化と期間ノート**
   - `wiki_core::normalize_body`、`wiki_core::period`（`weekly` 等の判定）、`wiki_core::template`（変数・許可書式・検証）。
   - Android と wiki-server の実装を置き換える。
   - `wiki.period` を種類、`wiki.template` をテンプレートの Content ID にする契約変更もここで行った（§11）。旧 `template=daily` を読むフォールバックを core に持つ。
2. **リンク**
   - 完了（抽出は `parse_links`、索引・解決は [link_graph.rs](../../../crates/wiki-core/src/link_graph.rs)）。同名の選択 UI だけ Kotlin。
3. **エディタ操作**
   - `toggle_quote`、`toggle_bullet`、`indent`、`outdent`、`backspace_outdent`、`continue_list` は完了（[edits.rs](../../../crates/wiki-core/src/edits.rs)）。入力は本文＋選択範囲、出力は本文＋選択範囲。
   - 完了（[edits.rs](../../../crates/wiki-core/src/edits.rs)、[outline_edit.rs](../../../crates/wiki-core/src/outline_edit.rs)、[completion.rs](../../../crates/wiki-core/src/completion.rs)）。
4. **インライン span**
   - 完了（`wiki_core::inline_spans` → UniFFI `inlineSpans` → `InlineSpan`）。Kotlin は `kind` と `bold` / `italic` を `SpanStyle` に写すだけ。
   - 見出し記号・引用記号の「隠す／出す」はまだ Kotlin のブロックマーカー判定。
5. **セグメント分割と表**
   - 完了（[editor.rs](../../../crates/wiki-core/src/editor.rs)、[table.rs](../../../crates/wiki-core/src/table.rs)）。
6. **検索の plain text / 抜粋**
   - 完了（[search.rs](../../../crates/wiki-core/src/search.rs)）。

## 7. テストの制約（更新）

Android の unit test は JVM で走るが、2026-12-01 に **ホスト用の `libfolio_core.so` をビルドして JNA でロード**できるようにした（`buildRustHost`、`FolioDocumentsTest`）。したがって、core に移したセマンティクスは instrumentation test を待たずに JVM で検証できる。

移行時に必要なもの:
- core の純粋関数に、現在の Kotlin テストと同じケースを移植する（Rust）。
- FFI の型・UTF-16 オフセット変換に対する JVM テスト（`FolioDocumentsTest` など）。
- UI の操作・IME・ジェスチャは引き続き instrumented test（エミュレータまたは実機）。今は UI テストが無いので、ここは別途整える。
- 移行途中は Kotlin の実装を残し、core の結果と比較する一時的なパリティテストを置く。移行完了で削除する。

この土台があるので、セマンティクスを core に移してもテストできない期間は生じない。

## 8. 未決

| # | 論点 | 選択肢 |
|---|---|---|
| 1 | `wiki-core` を Folio の文書コアとして拡張するか、`folio-core` を新設するか | `wiki-core` は既に文書モデルを持つので拡張が安い。`folio-core` は Folio 固有（期間・テンプレート・プロパティ）だけを持つ層にするなら分ける価値がある |
| 2 | instrumented test の実行環境 | Gradle managed device か、既存の実機（192.168.0.8）か |
| 3 | インライン span の範囲 | 決定: 意味の span（kind・bold・italic・target）は core、`SpanStyle` への変換だけ Kotlin。2026-12-01 に実施 |

## 9. 決定

- 2026-12-01: 文書セマンティクスは `wiki-core` に寄せる。Kotlin は表示・操作・状態だけを持つ。まず (1) 正規化と期間ノート、(2) リンク、(3) エディタ操作、(4) インライン span、(5) セグメント／表、(6) 検索抜粋の順で移す。
- 文書セマンティクスの別 crate（`folio-core`）は作らない。`wiki-core` が文書コアで、FFI の境界だけを `crates/folio-ffi` に分ける。Folio 固有の意味が大きくなった時点で再検討する。
- `wiki.period` を種類、`wiki.template` をテンプレートの Content ID とする契約は、この移行の (1) で core の契約として行った（§11）。`wiki.template_id` は廃止し、旧 `template=daily` を読むフォールバックを core に残した。

## 10. 実施済み（2026-12-01）

- `wiki_core::normalize_body` を追加し、`wiki-server` と Android（`folio-ffi` の `normalizeBody` 経由）が同じ関数を使うようにした。Kotlin の `normalizedPageBody` と wiki-server のローカル実装は削除した。
- これは移行の (1) の最初の部分。期間ノートとテンプレートの意味は §11 で core へ移した。

- 引用の行グループを core の `Document`（`BlockKind::Quote` の行範囲）から取るようにした。Kotlin の「直前の行が引用か」判定は削除し、`LivePreview` は core が返した継続行を描くだけにした（2026-12-01）。

## 11. 分離の実施（2026-12-01）

- `crates/folio-ffi` を新設し、`wiki-core` の `parse_document` / `normalize_body` を UniFFI で公開した（`libfolio_core`、Kotlin package `org.harmion.folio.core`）。
- `crates/client-ffi` から `harmion-wiki-core` 依存、`document.rs`、JNI の `parseDocument` / `normalizeBody` を削除した。SDK はデータプレーンだけになった。
- Android の `:folio` だけが `libfolio_core` と JNA を同梱する。`:mote` の APK には `libfolio_core.so` も JNA も入らないことを確認した。
- `FolioDocuments` が UniFFI の record / enum を画面側のモデルへ写す。`Document` / `Block` の型も `:sdk` から `:folio` へ移し、Mote の SDK には文書の型もパーサーも残らない。
- ホスト JVM 用に `buildRustHost` と `generateFolioCore` を Gradle に追加した。`:folio:testDebugUnitTest` は `target/debug/libfolio_core.so` を `java.library.path` / `jna.library.path` でロードする。
- 生成物は `android/folio/build/generated/folio-core`。ビルド時に `uniffi-bindgen` が生成するので手で編集しない。

- `wiki_core::inline_spans` を追加した（[inline.rs](../../../crates/wiki-core/src/inline.rs)）。太字・斜体・コード・`[[link]]` の span を core が返し、`LivePreview` は `SpanStyle` へ写すだけ、読み取り画面の `inlineText` も span から描く。Kotlin の `parseInline` と `Markdown.kt` の再実装は削除した。
- `parse_links` を UniFFI に出し、`FolioDocuments.parseLinks` / `sourceLinks` 経由にした。`Page.parseLinks` と `OutlineEdit.linkRanges` の Kotlin 実装を削除した。2026-12-29 時点で `LinkIndex` は FFI の `LinkGraphHandle` を保持し、タイトル・id 解決も core に移っている。別名と bare 64hex Content ID の解決はまだ未対応（D3）。

- `wiki_core::edits` を追加し、引用・箇条書きのトグル、インデント／アウトデント、行頭 Backspace、リスト継続を core に移した（[edits.rs](../../../crates/wiki-core/src/edits.rs)）。Kotlin の `Outliner.kt` と `ListContinuation.kt` は `EditResult` を `TextFieldValue` に戻す薄いラッパーだけになった。

- 続けて、リンク索引・解決（[link_graph.rs](../../../crates/wiki-core/src/link_graph.rs)）、アウトラインの折りたたみ・移動（[outline_edit.rs](../../../crates/wiki-core/src/outline_edit.rs)）、セグメント分割（[editor.rs](../../../crates/wiki-core/src/editor.rs)）、補完（[completion.rs](../../../crates/wiki-core/src/completion.rs)）、検索（[search.rs](../../../crates/wiki-core/src/search.rs)）、表（[table.rs](../../../crates/wiki-core/src/table.rs)）、デイリー／テンプレート（[daily.rs](../../../crates/wiki-core/src/daily.rs)）を core に移した。Kotlin は `TextFieldValue` / `EditorSegment` / `Page` への写像だけになる。
- `wiki.period` を種類、`wiki.template` をテンプレートの Content ID とする契約に変え、`wiki.template_id` を廃止した。`daily.rs` は旧 `template=daily` も読む。
- `wiki-core` 77、`folio-ffi` 8、Folio 185 テストが通る。
