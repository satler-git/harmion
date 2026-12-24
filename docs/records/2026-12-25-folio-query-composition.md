# Folio `!{{ query }}` 合成ブロック（2026-12-25）

## 実施

- **core（`crates/wiki-core/src/collection.rs`）**: `parse_collection_query_detailed` で構文エラー種別（空・`=` なし・空値・不正 kind・不正属性・未展開の `{placeholder}`・制御文字）を返し、既存 `parse_collection_query` と `CollectionTerm`（kind / 属性の完全一致）を維持した。`CollectionCandidate` trait・`collection_matches`・`select_collection`・`collection_members_limited` を追加し、kind と属性の AND、ID 昇順・重複除去・祖先除外・上限（`COLLECTION_MAX_ITEMS = 100`）と隠れ件数を評価する。`Embed::Query.terms = None` は構文エラー。`document.rs` にフェンス・インライン・不正構文の境界テストを追加した。
- **GUI 評価経路（`folio.rs` / `source.rs`）**: `Summary` に `CollectionCandidate` を実装し（属性の文字列・数値・真偽・配列メンバー、`wiki.tags` の tags 相当）、GUI の prefetch で `!{{ query }}` を summaries から評価する。一致項目の本文は開いているバッファを優先し、無ければ `workspace` を最大 100 件まで読んで `buffer.embeds` の `query:<text>` にキャッシュする（一致一覧の版・ID・タイトル・本文数から fingerprint を作り、変更時だけ再解決）。内部の `folio-settings` は結果から除き、自分自身（ホストページ）は祖先除外し、各項目のプレビューは `SeenResolver` で自分と経路上の項目を除外する。構文エラーは `EmbedState::QueryInvalid`、本文読込失敗は項目単位の `unreadable` とし、UI スレッドは decorate で RPC を呼ばない。
- **GUI 描画（`editor_proof.rs`）**: `EmbedState::Collection` / `QueryInvalid` を追加し、`!{{ query }}` をページ埋め込みと同じ Variant 1（背景なし・左 `[` ブラケット、キャップ 40px/深さ3 は36px、折りたたみ、Lucide アイコン）で描く。各項目は ID 順の読み取り専用ページ埋め込みプレビュー（深さ 1–2 は `page_embed_block_view`、深さ4以上は静かな「深すぎる」/リンクフォールバック）で、項目を開く操作は元ページを開く。状態表示は 0 件「該当なし」・構文エラー「条件が不正です」・本文読込失敗「読み込めません」・上限超過「他 N 件」・深さ超過「深すぎる」。カーソルまたは選択が条件行にある間は元のソース行を編集する（既存の Live Preview 規則をそのまま使う）。
- **server / 購読**: 追加の契約変更は不要だった。既存 `Summary` の `kinds` / `attributes` / `rev` / `content_type` と購読スナップショット・変更通知、`workspace` の本文でクエリ評価に必要なメタデータが揃うことをテストで確認した。
- **結合**: デイリーテンプレート内の `!{{ kind=wiki, wiki.daily-ext-date = {today} }}` がテンプレート展開後に `!{{ ... 2026-12-21 }}` となり、生成されたデイリーノートを開くと合成ブロックとして評価・描画される統合テストを追加した。

## 決定・自律判断

- `!{{ query }}` の対応構文は正本（daily-note §4、Android `CollectionEmbed.kt` / `Requests`、既存 `collection.rs`）に合わせ、kind と文字列属性の完全一致のカンマ区切り AND のみとした。`!=` / 比較演算子 / `sort=` は未決・未実装とし、既存テストの拒否動作を維持した。
- 結果は常に Content ID 昇順で決定的にし、自己・循環は祖先除外と `SeenResolver` の経路除外で防ぐ。深さ上限は現行のネスト埋め込みと同じ「深さ3まで展開、4以上はフォールバック」に合わせた。
- 評価は購読 summaries だけで行い、本文だけを前読みでキャッシュする（decorate 中は RPC なし）。結果上限は 100 件とし、超過は静かに「他 N 件」と出す。
- 項目は読み取り専用（collection の正本 §3: 読み取り専用、各項目を開いて元で編集）。そのため編集可能な埋め込みの in-place 挙動は付けず、開く操作のみを残した。

## 検証

- `cargo nextest run -p harmion-wiki-core -p harmion-wiki-server -p harmion-wiki-gui -p harmion-wiki-lsp --locked --no-fail-fast`（670 passed / 1 skipped）
- `cargo clippy -p harmion-wiki-core -p harmion-wiki-server -p harmion-wiki-gui -p harmion-wiki-lsp --all-targets --locked -- -D warnings`
- `cargo fmt --all -- --check`
- `perl scripts/check-doc-links.pl`
