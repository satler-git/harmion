# Folio Desktop の埋め込みのリンク解除（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[crates/wiki-core](../../crates/wiki-core)

## 1. 概要

Folio Desktop の新シェル（`--folio-shell`）の埋め込み上キャップ `⋯` メニューに「リンク解除」を追加した（マージ 8b9bc31、実装 22c01de）。解除の意味論は Android の実装（[android-design.md](../apps/folio/android-design.md) §10）に一致させ、Android と同じ単純解除にした。判断の正本は [design.md](../apps/folio/design.md) §5.3、実装状況は [status.md](../apps/folio/status.md) §3。

## 2. 実装内容

- 埋め込みの上キャップ `⋯` メニューに「リンク解除」を追加した。対象はページ埋め込み、snippet の `![[id]]` と `!` フェンス、`!{{ }}` クエリ、解決済み Interpreter、未解決の非 Interpreter 埋め込みの既存メニュー。
- 解決済み Interpreter は「参照をコピー」を残したまま「リンク解除」を追加する。未解決 Interpreter・未接続／エラー行はメニューなしのまま。
- ページ埋め込みは行頭の空白を保ち、最初の `!` だけを外して `[[...]]` に戻す（target・label・fragment を保持）。
- それ以外（`!` フェンス、`!{{ }}` クエリ、Interpreter）はその行（複数行フェンスはブロック全体）を改行ごと削除し、前後に余分な空行を残さない。
- `crates/wiki-core` に `embed_removal_range` を追加し、埋め込みの行範囲の計算を共有する。ページ埋め込みの `!` 1文字外しは GUI 側で行う。
- 解除はその編集欄の `EditorRef::replace` による1回の undo 可能な編集にする。ホスト本文は dirty になり、通常の自動保存に乗る。
- 範囲が変わっていた／見つからない場合は何もしない（安全側）。
- ネスト埋め込みは編集対象バッファを編集し、ホストの本文は変えない。解除後は既存 prefetch が `direct_embeds` を更新し、未使用バッファを解放する。

## 3. Android との整合

- Android は上キャップの操作に「取り込みを解除」を持ち、ページ取り込みの解除は先頭の `!` を外して通常リンクに戻し、その他の種類は該当行を削除する。解除は undo で戻せる（[android-design.md](../apps/folio/android-design.md) §10）。
- Desktop の解除も同じく `!` 外し／行削除のみで、ページ埋め込みの target・label・fragment と行頭の空白を保持する。解除は1回の undo で戻せる。
- 未解決の非 Interpreter 埋め込みの既存メニューにも「リンク解除」を足した点だけが Android の文言・入口と異なる。

## 4. 設計判断

- **2択確認ダイアログを実装しない理由**: 要件 §5.3 は「本文を残して独立した Content にする」か「参照だけを外す」かの2択確認を求めているが、Android の実装は `!` 外し／行削除のみであり、独立 Content の作成・本文参照の置換の意味論が未決である。Desktop だけ2択にすると Android と挙動がずれるため、Android と同じ単純解除にした。残制限として記録し、意味論が決まった時点で両方を揃える。
- 解除をホスト本文ではなく編集対象バッファの編集にした。ネスト埋め込みでは外側のホストを変えず、解除した埋め込みの親バッファだけが dirty になる。通常の自動保存・undo・バッファ解放の経路をそのまま使う。
- 範囲がずれた・見つからない場合は何もしない。装飾後に本文が変わっていても、古いクリックで別の箇所を消さない。
- 範囲計算は `wiki-core` の `embed_removal_range` に置き、Android と行削除の規則を共有する。

## 5. テスト

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: 284 passed / 1 skipped（2026-12-22）。
- 追加テストは、ページ埋め込みの `!` 外し（行頭の空白・label・fragment 保持）と1回の undo、`!` フェンス／`!{{ }}`／Interpreter の行削除と余分な空行を残さないこと、範囲不一致時に何もしないこと、ホストの dirty と自動保存、ネスト埋め込みが編集対象バッファを編集してホストを変えないこと、未使用バッファの解放、メニュー項目の有無（解決済み・未解決・未接続／エラー）を確認する。
- server 80・core 111 は変更なし。合計 475 passed / 1 skipped。

## 6. 残制限

- 要件 §5.3 の2択確認ダイアログ（本文を残して独立した Content にする／参照だけを外す）は無い。単純解除のみ。
- フラグメント付き埋め込み・深さ3は既存 design どおりキャップにメニューを出さないため解除不可。
- 深さ4以上のリンクフォールバックにもメニューなし。
- 読み取り専用プレビュー内のネスト埋め込みは編集欄ハンドルを持たないため解除メニューなし。
- 未解決 Interpreter・未接続／エラー行は解除不可（再実行のみ）。
- 解除後に未使用になったバッファの解放は既存の prefetch 経路に依存する。

## 7. 参照

- 実装状況: [status.md](../apps/folio/status.md) §1・§3・§5
- 設計: [design.md](../apps/folio/design.md) §5.3
- Android の解除: [android-design.md](../apps/folio/android-design.md) §10
- 比較: [2026-12-22-folio-desktop-elyx-comparison.md](2026-12-22-folio-desktop-elyx-comparison.md)
- 計画と決定: [roadmap.md](../roadmap.md)（W-11）
