# Folio Desktop の Interpreter 表示と再実行（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[apps/wiki-server](../../apps/wiki-server)

## 1. 変更

Folio Desktop 新シェル（`--folio-shell`）に、Interpreter（`![provider(args)]`）の表示と再実行を 99c54a4（マージ、実装 541114b）で入れた。旧シェルが既定のままなのは変わらない。

### 1.1 表示

- 埋め込みと同系統の静かな枠。上キャップは登録名を最後の `/` で provider 名と種別に分け（スラッシュなしは名前のみ）、本体に `display` を出す。操作は再実行と `⋯` メニュー（既存の「参照をコピー」のみ）。下端は 1px の閉じ線、本体は角丸。折りたたみは持たない。
- 成功キャップは `partial` なら小さく「一部」を出す。
- エラーは危険色を使わず静かな1行で、日本語見出し「実行できませんでした」に code と message を控えめに添え、再実行アイコンのみを置く。未接続は同じ静かな1行で「未接続」と再実行アイコンのみ。詳細は stderr に出す。
- `Unresolved` の間は Interpreter 専用のプレースホルダ（provider 分割表示と「参照不可」、メニュー・再実行なし）を出す。
- 深さ4以上はクリック不可のプレーンテキスト（`LINK_OFF` アイコンと `provider(args)`）。
- `text/markdown` はリッチ描画せずプレーンテキストとして出す。JSON は等幅、未知の media type は型名を添える。

### 1.2 解決と再実行

- `EmbedRef::Interpreter` に `args` を保持し、キャッシュキーに provider と args を含める。
- `depth: N`（空白許容）だけを `depth` に変換し、旧シェルの `markdown.rs` と `source::interpreter_depth` で共通化する（3 に clamp）。
- prefetch/effect が `provider_call` を呼び、decorate はキャッシュを読むだけ。
- fingerprint は手動再実行 nonce、保存済み rev、一覧 summaries の全 `(id, rev)`、アプリ内の `embed_revs` から計算する。入力中の未保存下書きは含めず、再呼びしない。保存確定・一覧 refresh・他ページの更新／削除・手動再実行で再解決する。
- 再実行カウンタは buffer 解放／タブ終了で掃除する。

### 1.3 `WikiSource::provider_call`

- `WikiSource::provider_call(provider, id, args)` を追加した。`LocalSource` は `provider_call` RPC に `{name, id, args, depth?}` を送る。
- transport 失敗と 503 は `Unavailable`、JSON-RPC エラーは `Failed { code, message }` にする。
- `provider_call` の失敗では接続状態を失敗にしない（provider 呼び出しはページに従属するため）。成功／エラー時に status signal を同期する。

## 2. 設計判断

- **静かな枠**: 埋め込みと同じ上キャップ・本体・下端 1px の閉じ線に揃え、D-57 の「エラーも強調しない」に従った。エラーでも再実行だけを残し、詳細は stderr に逃がす。
- **decorate と RPC の分離**: 表示の decorate はキャッシュだけを読み、provider 呼び出しは prefetch/effect に集約する。既存の埋め込み解決と同じくくりにした。
- **下書きで呼ばない**: fingerprint に入力中の本文を含めないことで、1文字ごとに同期 RPC が走るのを避けた。保存確定や一覧更新で版が変わったときだけ呼び直す。
- **depth 引数の共有**: 旧シェルと新シェルで `depth: N` の解釈がずれないよう `source::interpreter_depth` に一本化した。
- **接続状態**: provider が未接続でも wiki サーバ自体は生きていることがあるため、`provider_call` の失敗で全体をオフラインにしない。成功時に `mark_connected` して status signal を同期する。

## 3. レビュー指摘と修正

- **下書きごとの同期 RPC**: fingerprint に本文を含めると入力のたびに `provider_call` が走っていた → 保存済み rev と一覧の版だけにし、入力中は再呼びしないようにした。
- **他ページ更新で stale**: 他ページの版が変わっても Interpreter のキャッシュが残っていた → fingerprint に全 summaries の `(id, rev)` とアプリ内 `embed_revs` を含め、他ページの更新／削除でも再解決するようにした。
- **depth 引数の空白**: `depth: 2` のようにコロンの後ろに空白があると解釈できなかった → 前後の空白を許容し、旧シェルと共通化した。
- **エラー code/message と日本語見出し**: サーバのエラーをそのまま出していた → 見出し「実行できませんでした」に code と短い message を添え、詳細は stderr にした。
- **角丸**: Interpreter の本体と下端が角丸でなかった → 本体と閉じ線を角丸に揃えた。
- **rerun 掃除**: タブを閉じても再実行カウンタが残っていた → buffer 解放／タブ終了で掃除するようにした。
- **Unresolved プレースホルダ**: 未解決時に通常の埋め込み用プレースホルダが出ていた → provider 分割表示と「参照不可」の専用表示にし、メニュー・再実行を外した。
- **depth4 非クリック**: 深さ4以上の Interpreter がリンクとしてクリックできていた → 対象ページが無いのでクリック不可のプレーンテキストにした。
- **partial 表示**: 部分結果の印が無かった → 成功キャップに小さく「一部」を出した。
- **接続状態**: provider 呼び出しの失敗で接続点が赤くなっていた → `provider_call` の失敗では接続状態を失敗にせず、成功／エラー時に status signal を同期するようにした。

## 4. 残制限

- ローカル `provider_call` は wiki provider（`wiki/backlinks`・`wiki/outline`・`wiki/transclude`）のみ。node 接続先の他 provider と遠隔 provider は未対応。
- args は生のまま送り、`depth: N` のみ変換する。query 引数の完全解釈と default query 合成は未実装。
- timeout・capacity・loading 表示・stale キャッシュ・取得時刻表示・ストリーミングは未対応。
- 同期 RPC のため、保存確定・refresh・他ページ更新のたびに同期呼び出しが走る。
- fingerprint が他ページの版一覧を含むため、無関係なページの更新でも再実行され得る。
- `text/markdown` はリッチ描画せずプレーンテキスト表示。
- ページ内から Interpreter 埋め込みを削除しても、再実行カウンタはそのページのタブ終了／buffer 解放まで残る。
- `Unresolved` プレースホルダは prefetch 完了まで一時的に表示される。

## 5. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: 221 passed / 1 skipped（2026-12-22）。
- `nix develop --command cargo nextest run -p harmion-wiki-server --locked`: 70 passed（2026-12-22）。
- `nix develop --command cargo nextest run -p harmion-wiki-core --locked`: 100 passed（2026-12-22）。
- Interpreter のテストは、表示と decorate が provider を呼ばないこと、エラー／未接続の静かな1行と再実行のみ、再実行で表示が更新されること、下書きでは呼ばず保存後に再呼びすること、キャッシュキーに args を含むこと、他ページの更新／削除で再解決すること、`partial` の「一部」、タブ終了での再実行カウンタ掃除、未解決プレースホルダ、深さ4の非クリック、`depth` 引数の空白許容を確認する。
- `perl scripts/check-doc-links.pl` でリンク切れが無いことを確認した。

## 6. 参照

- 実装状況: [status.md](../apps/folio/status.md) §1・§3・§5
- 設計: [design.md](../apps/folio/design.md) §5.5
- 計画と決定: [roadmap.md](../roadmap.md)（D-57・W-11）
