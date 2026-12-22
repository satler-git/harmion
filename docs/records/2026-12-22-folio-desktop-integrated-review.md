# Folio Desktop 統合レビューで見つかった不具合の修正（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI・ローカル wiki-server・wiki-core・folio-ffi・Android 共有判定 / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[apps/wiki-server](../../apps/wiki-server)、[crates/wiki-core](../../crates/wiki-core)、[crates/folio-ffi](../../crates/folio-ffi)

## 1. 変更

Folio Desktop の統合レビューで見つかった不具合を修正した。データ層・サーバ・core は a7c646a（マージ 24562a8）、GUI は 6d7444f（マージ e4b79fe）。コードは変えず docs だけを更新した。

### 1.1 データ層・サーバ・core（a7c646a）

- Export/Import に添付 Content の属性（`attributes` / `kinds` / `rev` / `created` 等）と原本 `originals/<hash>` を追加した。Import は attributes / originals を復元し、既存 Content の再 import では `rev` / `created` を維持する（`updated_at` / `updated_label` 等はファイル値）。Export は CAS に無い original を manifest に `present:false` で記録し、JSON の binary は base64 にする。Import は hash 不一致の original をエラーにし、hash 形式でないファイルは無視する。
- リンク解決を `transclude::LinkResolver` / `LinkView` に統一した。`list` / `workspace` / provider が同一索引（タイトル・別名→id を O(N) で1回構築、`id:` / `#fragment` を除去、曖昧なタイトル／別名は未解決、embed は links/backlinks から除外、自己リンクは outgoing に含めて backlinks には含めない）を使う。wiki-core の `LinkIndex` も embed を除外する。
- `protected_block_lines` は `parse_document` が失敗したとき、閉じフェンス／未閉じの EOF、行全体の embed、`|` で始まる表行を保守的に保護する。`task_item_at` / `toggle_task_at` / `toggle_task` は保護行を拒否する。
- 添付は原本 CAS 登録と Content 作成を分離し、同一 hash でも別 Content を作る。寸法は実バイトから導出し、クライアント指定の `width` / `height` を無視する。既存テストの期待値を是正した。
- ソケット行上限は上限付き読み取り（`fill_buf` / `consume`）でメモリ確保前に検出して 413 を返す。UTF-8 不正は 400。
- CAS の I/O・hash・base64 は state mutex の外に置き、ロック内は Content の読み書きと永続化のみにした。CAS は hash 形式検証・小文字正規化・bytes の hash 一致検証・既存ファイルのサイズ／hash 検証と破損置換・ディレクトリ 0700・トラバーサル拒否を行う。
- `attachment_gc` RPC と CLI `wiki-server attachment_gc` を追加した。Content の `attachment.hash` 参照を走査し、未参照 hash のみ削除する（即時削除はしない）。
- node backend は `content_from_view` で非 wiki attributes と extra を保持し、`create_fields` で非 wiki を含む全 attributes を送信する。添付バイト列は node 未対応のまま（`attachment_put` / `attachment_get` / `attachment_gc` は 501、limitations に明記）。
- inline bare URL は直前が ASCII 英数字または `_` なら開始しない。
- folio-ffi に `ListControl` / `list_control_for_line` / `visible_list_controls` を公開し、Android の `FolioDocuments.kt` / `ListControls.kt` が core の protected 判定と `hasChildren` を共有する（Android のビルド検証は環境上未実施）。
- テスト: server / core / ffi は 222 passed、0 skipped。

### 1.2 GUI（6d7444f）

- 外部更新・競合リロードの clean install で `EditorData::clear_history` を直接呼び、Undo 履歴をクリアする。
- IME preedit 保留の install は dirty / `save_generation` を確認し、保留中の編集があれば破棄する（上書きしない）。`on_buffer_change` で `pending_workspace` を無効化する。
- fold 位置を `TextEdit(start/old_end/new_end)` で写像してから `retain_folds` する（折りたたみ行より上の編集に追従）。
- `flush_all` を全 buffers 対象にし、pin された dirty／競合も保存して失敗で close を prevent する（clean な conflicted は従来どおり閉じられる）。
- 埋め込み先の一時読込失敗は rev=None でキャッシュし、status 復帰／refresh で再試行する。
- 日付オーバーレイをモーダルより下の描画順にし、フォーカス復帰をモーダルスタック対応に一元化する。
- `save_active` / `close_tab` / `flush_all` で未確定の `title_draft` を commit してから flush する。
- `Ctrl+R` の `refresh_summaries` は rev が異なる clean・非 preedit・非 conflict の開きタブ本文を workspace から install する（dirty は保持、rev 一致時は余分な RPC なし）。
- 保存成功時に `replace_summary`（counts 保持）し、`FakeSource` も save / update_title で summaries を更新する。
- 埋め込み出現のキャッシュキーを `block.start` から `ordinal:embed_cache_key` に変更し、無効な `EmbedView` を剪定する。
- タイトル入力欄を外側に固定し、`title_error` のみ `dyn_view` に分離する（エラー変化でフォーカス維持）。
- `last_editor_focus` を保持し、モーダル終了時は最後の editor（埋め込み出現を含む）へ復帰する。
- 本文とタイトルの同時競合では body save 前に fields を捕捉し、Title が含まれるなら下書きが committed と同じ値でも `update_title` する。
- 添付キャッシュを `(ContentId, hash)` キー＋LRU 上限8件にし、`resolve_embed` で bytes の SHA-256 と `attachment.binding` を検証する。
- `prefetch_one` の clone を借用に変更する（summaries Vec の clone は残る）。
- リンク装飾用の titles はページのみにし、snippet / attachment を既知扱いしない。
- `new_page` で `rebuild_titles` と全 buffer の `redecorate_all` を行う。
- `Shift`＋クリック（NewWindow 保留）は未作成ページを作らず chooser も起こさない無副作用の return にする。
- `go_history` で履歴先が別タブに開いている場合も元タブの `history_index` を更新する。
- `refresh_buffer_meta` の失敗時に status を同期する。
- `#fragment` の見出しスクロールを実装する（新規タブはマウント待ちの `pending_fragment` 経由）。
- ルート `handle_key` のモーダル分岐で、フォーカスが外れていても表面へ戻す。
- 新シェルのコードブロックを `highlight::line` と `SYNTAX_*` トークンで着色する（対応言語のみ。ledger / rust / json）。
- テスト: gui 308 passed / 1 skipped。

## 2. 残制限（W-12 で扱う前提）

- `DocumentBuffer` は editor / host / cells を1組だけ持ち、複数ウィンドウで共有すると競合する（`ViewState` 分割が必要）。
- fold はタブの `Signal<Vec<usize>>` のまま（`ViewState` 化は W-12）。
- 保存の in-flight 管理は `save_generation` のみで、`edit_token` / `basis` / `request_id` は未導入。
- `pending_workspace` は単一スロットで、複数 view の調整はしない。
- buffer のライフサイクル（release / pin）は単一 `FolioState` 前提。
- 埋め込みキャッシュの prefetch は root 単位で、root 非依存の共有キャッシュ化は未実施。
- `title_draft` / `saved_title` は buffer 単位で、複数 view 共有はない。
- `FolioState` は単一インスタンス前提。
- `prefetch_one` の summaries Vec clone は残る。
- シンタックスハイライトは `highlight::line` の対応言語（ledger / rust / json）のみ。
- Android の Kotlin 変更はビルド未検証。
- 要件 §5.3 のリンク解除2択確認は単純解除の現決定に合わせて要件本文を更新した（2択は将来の検討）。
- 旧記録の「base64 の decode も lock 内」は誤りで、decode も lock 外。status と旧記録の追記で訂正した。

## 3. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: gui 308 passed / 1 skipped。
- `nix develop --command cargo nextest run -p harmion-wiki-server -p harmion-wiki-core -p harmion-folio-ffi --locked`: 222 passed、0 skipped（server 90、core 115、ffi 17）。
- `perl scripts/check-doc-links.pl` でリンク切れが無いことを確認した。

## 4. 参照

- 実装状況: [status.md](../apps/folio/status.md) §1・§2・§3・§5
- 設計: [design.md](../apps/folio/design.md) §5.1・§5.3・§5.4・§5.5・§10
- 要件: [requirements.md](../apps/folio/requirements.md) §5.3
- 計画と決定: [roadmap.md](../roadmap.md)（W-11・W-12）
- 先行記録: [2026-12-22-folio-desktop-ime-delete-attachments.md](2026-12-22-folio-desktop-ime-delete-attachments.md)
