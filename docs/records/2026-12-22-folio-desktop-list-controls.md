# Folio Desktop の箇条書きガター・折りたたみ・タスクリスト・インデントガイド（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[crates/wiki-core](../../crates/wiki-core)

## 1. 変更

Folio Desktop の新シェル（`--folio-shell`）と実証（`--line-look-proof`）が共有する `editor_view`（`apps/wiki-gui/src/editor_proof.rs`）に、箇条書きガター・折りたたみ・タスクリスト・インデントガイドを入れた（コミット b2c20c9、マージ 313cfbf）。判断の正本は [design.md](../apps/folio/design.md) §5.1、実装状況は [status.md](../apps/folio/status.md) §3。

- コア（`crates/wiki-core/src/list_controls.rs`）: Android の `ListControls.kt` / `Outliner.kt` / `EditorTextRun.kt` のロジックを移植した。タスク項目の判定（`- [ ]` / `- [x]` / `*` / `+`）、タスクチェックの切替（1回の編集、キャレット保持）、`ListControl`（タスク・子持ち項目・folded）、実線/破線のインデントガイド、`reveal_folds`、`guide_offset_em`、`protected_block_lines`（Code/Table/Embed を跨ぐ fold を拒否）を持つ。既存の `outline_edit` の fold・boundary ヘルパと共有する。
- ガイドの規則: 同深度に2兄弟以上あれば実線、子ブロックを挟む親兄弟は親アンカーの破線。同深度は同じ x（最も内側のインデント文字の位置）に置き、fold で隠れた行は除外する。実線は 2px、破線は 3px on/6px off。行高は本文フォント（15px×1.75=26.25）から導出し、隣接行で連続させる。
- Desktop の描画（`editor_proof.rs` / `folio.rs`）: 非アクティブ行で箇条書きを 18px 枠内 5px ドット、タスクを 16px チェックボックス（未完了は枠、完了は `accent` 面＋チェック＋本文取り消し線）として `LineLook` の Widget で描く。カーソル行はソース記号を淡色のまま出す。
- 操作: チェックボックス／シェブロンのクリックで編集・fold（1回の undo、キャレット保持）。`Ctrl+Enter` でもキャレット行のタスクを切り替える。fold シェブロンは左ガターのゼロ幅 inline Widget（負マージン、本文をずらさない）で、アクティブ行でも表示・クリックできる。隠れた行は `Row::Block` の高さ0で折りたたみ、折りたたみ行の末尾に控えめな「 …」を非編集ウィジェットで表示する。キャレットが隠れた行へ入ると `reveal_folds` で展開し、折りたたみで選択が隠れるならキャレットを親行頭へ移す。`↑`/`↓` は隠れ行をスキップする（PageUp/PageDown は未対応）。
- 状態: fold は `FolioTab` ごとの Signal（タブの ViewState。Undo 対象外・永続化なし、タブ遷移でリセット）。Code/Table/Embed 内の行にはガイド／シェブロンを出さない。IME preedit 抑制は維持する。

## 2. Android からの移植と共有

- Android の Kotlin 実装（`ListControls.kt` / `Outliner.kt` / `EditorTextRun.kt`）を `crates/wiki-core/src/list_controls.rs` に移植し、`wiki-core` の公開 API に加えた。Desktop は crate を直接使う。
- `outline_edit` の `boundary` / `line_start_at` / `line_end_at` を `pub(crate)` にし、`protected_block_lines` / `fold_range_with` / `hidden_line_indices_with` を新設して、fold とガイドが同じ境界判定を共有する。`list_controls` は独自の行境界・ブロック判定を持たない。
- オフセットは core ではバイト。`folio-ffi` の UTF-16 変換は追加しておらず、Android は従来の Kotlin 実装のまま残置。Android の新 API への移行は未実施。

## 3. レビュー指摘と修正

| 指摘 | 修正 |
|---|---|
| ネストした破線ガイドの x が実線や親の列とずれる | アンカーを「最も内側のインデント文字」に統一し、同じ深さの実線・破線と、子ブロックを挟む破線が同じ x を使うようにした。空白行や非リスト行も親アンカーの x を使う。 |
| インライン Widget の行高が本文とずれ、隣接行のガイドに隙間ができる | 行高を本文フォント（15px×1.75=26.25）から導出し、ベースラインと descent からマージンを計算して、ガイドが行の上端から下端まで届き隣接行で連続するようにした。 |
| Code/Table/Embed 内にガイドや fold が出る／そのブロックを跨いで折りたためる | `protected_block_lines` でブロック内の行を除外し、ガイド・シェブロンを出さない。`fold_range_with` が保護行を跨ぐ fold を拒否する（部分折りたたみなし）。`retain_folds` も無効な fold を落とす。 |
| `↑`/`↓` が隠れた行へ着地して fold が勝手に開く | フォーカス中の main editor だけで `skip_fold_motion` が隠れ行をスキップする。埋め込みエディタと表セルは独自の矢印処理を保つ。fold は維持する。 |
| 子孫にキャレットがある状態で fold するとキャレットが隠れる | fold 適用前に、選択・キャレットが隠れる場合は親行頭へ移す。キャレットが隠れた行へ入ったときは `reveal_folds` で展開する。 |
| 折りたたみの省略表示がソース文字列になっている | 行末の「 …」は非編集ウィジェットとして描き、ソース本文を変えない。 |
| アクティブ行では fold シェブロンが出ない／fold できない | シェブロンを左ガターのゼロ幅 inline Widget（負マージン）にし、アクティブ行でも表示・クリックできる。 |
| チェック切替でキャレットが動く／undo が複数になる | `replace_and_select` で既存の anchor/focus を保ったまま1回の編集として書き、undo 1回で戻す。fold は ViewState で Undo 対象外。 |
| boundary とブロック境界のロジックが重複する | `outline_edit` のヘルパを共有し、`list_controls` から再利用する。 |

## 4. 残制限

- 折り返しのある論理行では、ガイドは最初の視覚行のみに描かれる。
- PageUp/PageDown は hidden block をスキップしない。
- Code/Table/Embed を子に含む項目は fold 自体を拒否する（部分折りたたみなし）。
- 埋め込み内のエディタは fold を持たない。
- ガイド x は本文スペース幅×インデントバイト列で計算するため、タブとスペースの混在でずれ得る。
- ヒットエリアはチェック 16px / シェブロン 18×22px で、design §10.3 の推奨 28px より小さい。
- 折りたたみ省略記号はソースではなく非編集ウィジェット。
- Android の Kotlin 実装は残置され、`folio-ffi` 公開・Android 移行は未実施。

## 5. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server -p harmion-wiki-core --locked`: 468 passed / 1 skipped（gui 277、server 80、core 111。skipped は実 Neovide を開くテスト）。
- `harmion-wiki-core` の `list_controls` テストは、タスク判定と切替、`ListControl`、実線/破線ガイドの x と親接続、入れ子の破線と空白行、Code/Table/Embed の除外と fold 拒否、`reveal_folds`、`guide_offset_em` を確認する。
- `harmion-wiki-gui` のテストは、ドットとチェックボックスの描画、完了タスクの取り消し線、クリックと `Ctrl+Enter` の1回 undo とキャレット保持、カーソル行のソース表示、fold の ViewState と undo 非対象、隠れ行の展開、`↑`/`↓` スキップ、キャレットの親行移動、省略記号、アクティブ行の fold、ガイドの x と連続、Code 内の非表示、タブごとの fold リセットを確認する。
- `perl scripts/check-doc-links.pl` でリンク切れが無いことを確認した。

## 6. 参照

- 実装状況: [status.md](../apps/folio/status.md) §3
- 設計: [design.md](../apps/folio/design.md) §5.1
- 比較記録: [2026-12-22-folio-desktop-elyx-comparison.md](2026-12-22-folio-desktop-elyx-comparison.md)
- 計画と決定: [roadmap.md](../roadmap.md)（W-11）
