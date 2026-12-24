# Folio デイリー属性とテンプレート展開（2026-12-25）

## 実施

- **core（`crates/wiki-core/src/daily.rs`）**: デイリー属性モデル `DailyAttributes`（`wiki.period` / `wiki.date` / `wiki.template` の正規化）と、`daily_date` / `daily_matches` / `daily_priority_match` を実装した。`wiki.date` は実在する ISO 日付だけを採用し、`wiki.period` が `daily` 以外ならデイリーとみなさない。`wiki.period` が無く `wiki.template=daily` の旧データを読み、属性の無い旧 ISO タイトルページは検索のフォールバック（優先度1）で扱う。別日の `wiki.date` を持つページはタイトル一致でも再利用しない。
- **テンプレート展開**: `{変数|フィルタ}` を実装した。変数は `today` / `yesterday` / `tomorrow` / `now` / `title` / `week` / `month` / `year`。日付フィルタは `%Y %m %d %H %M %S %j %a %A %b %B %%`（英語の曜日・月名、日付計算は自前で leap year と ISO 週に対応）、`title` は `slug`。コードフェンス・インラインコード内は置換せず、`\{` をリテラル `{` にする。連長レンダラ `render_template` は Android のテスト同様に未知変数を残し、不正指定子は既定フォーマットへフォールバックする。厳格な `render_template_checked` / `validate_template` は未知変数・不正フィルタ・不正指定子でエラーを返し、生成を止められる。`TemplateVars::for_day` は `tomorrow` と `now` を導出し、GUI はローカル時刻の `now` を渡す。
- **server**: `create_page` RPC が任意の `attributes`（`namespace` / `key` / `value` の配列）と `kinds` を受け取れるようにし、`State::create_page_with` が属性を正規化（同一キーは後勝ち、空 key や制御文字は 400）して保存する。`wiki` kind は常に付与し、`Summary` / `list` / `workspace` / `PageInfo` に属性と kind がそのまま返ることをテストした。既存の `create_page` 経路・保存・購読契約は変えていない。
- **GUI**: `WikiSource::create_page_with` を追加（`LocalSource` は RPC に属性/kinds を送る）。デイリー生成は `folio-settings`（無ければ「設定」タイトル）の `user.daily-template` からテンプレート Content を読み、先頭 frontmatter の `user.*` を新規ページへコピーして本文を展開し、`wiki.period=daily` / `wiki.date` / `wiki.template` を付ける。テンプレート未存在・読み込み失敗・厳格エラー・空結果は `# YYYY-MM-DD\n\n` にフォールバックする。既存デイリーは属性優先（`wiki.period` / `wiki.date`、旧 `wiki.template=daily`）で探し、カレンダーのドットとパレットの重複判定も同じ優先度を使う。同じ日の再オープンでページを重複させない。
- 設定画面 UI は対象外とし、設定 Content の読み取りと既定値フォールバックに留めた。

## 決定・自律判断

- 未知のテンプレート変数は Android 実装のテストに合わせて連長レンダラでは残し、厳格版で停止する。テンプレートの不正はデイリー生成を壊さず既定本文へフォールバックする。
- `today` / `yesterday` / `tomorrow` の既定フォーマットは `%Y-%m-%d`、`now` は `%Y-%m-%d %H:%M:%S`。`week` / `month` / `year` は定期ノートの期間識別子（`YYYY-Www` / `YYYY-MM` / `YYYY`）とした。
- `wiki.date` が別の日を指すページは、タイトルが一致しても別の日のデイリーとして再利用しない（属性を第一優先にする）。
- 設定 Content の識別は Android と同じ `kind=folio-settings` を優先し、旧 Desktop の「設定」ページも読む。

## 検証

- `cargo nextest run -p harmion-wiki-core -p harmion-wiki-server -p harmion-wiki-gui -p harmion-wiki-lsp --locked --no-fail-fast`
- `cargo clippy -p harmion-wiki-core -p harmion-wiki-server -p harmion-wiki-gui -p harmion-wiki-lsp --all-targets --locked -- -D warnings`
- `cargo fmt --all -- --check`
