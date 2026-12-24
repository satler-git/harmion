# Folio データ層（保存 worker・C-8・購読）（2026-12-25）

Step 0〜4 のデータ層作業を完了した。

## 実施

- **server 保存契約（Step 0）**: `save_batch` は複数 Content を全却下/全確定の1トランザクションで扱い、受領結果と変更ログに同じ `sequence` を付ける。既存の `save` 経路と同じ変更ログへ載せる。
- **GUI 書き込み状態（Step 1）**: WritePlan・`edit_token`/basis・`WriteLog`・`save_generation` で保存を管理し、結果不明は同一 `request_id` の同一計画を再送する。
- **保存 worker（Step 2）**: `save_batch`/basis を専用 worker で実行し、Content ごとに待機せず並列化する。結果はプレーンなイベントで UI スレッドへ戻し、ウィンドウ終了は未確定保存の確定後に完了する。
- **server 購読（Step 3）**: `subscribe`/`resume`、分割スナップショット、`changes`、`heartbeat`、`reset_required`、有界変更ログ、接続先/条件/世代付きカーソル、node 購読ポンプを実装した。node の保存と購読は別 runtime/client で進み、保存は store mutex を保持せず node を呼ぶ。node の reset・切断は server の reset_required へ写像する。`watch` は互換維持。
- **GUI 購読（Step 4）**: 専用の購読 worker で subscribe/resume を回し、snapshot を `snapshot_end` で一括公開、`changes` を `sequence` 単位で適用する。自分の保存エコーと未確定保存を保留し、dirty な外部更新は下書きを保って競合へ、削除は下書きを残して編集停止、IME 中は Content ごとに最新1件を保留する。カーソルは接続先と条件のキーでオフライン本文キャッシュと分離し、`reset_required` で破棄する。購読非対応 server では `watch`/明示 refresh へフォールバックする。
- **ドキュメント**: [status.md](../apps/folio/status.md)・[text-buffer.md](../apps/folio/text-buffer.md)・[design.md](../apps/folio/design.md)・[roadmap.md](../roadmap.md) を同期した。

## 検証

```sh
nix develop --command cargo nextest run \
  -p harmion-wiki-gui -p harmion-wiki-server \
  -p harmion-wiki-core -p harmion-wiki-lsp \
  --locked --no-fail-fast
```

645 passed / 1 skipped。

`cargo clippy --all-targets --locked -- -D warnings`、`cargo fmt --all -- --check`、`perl scripts/check-doc-links.pl` が成功した。

## 残り

W-10 の `!` フェンス1回保存化、旧 `save`/`watch` の削除、右上の状態ドットからのポップオーバー、Neovim/LSP の購読移行は後続。
