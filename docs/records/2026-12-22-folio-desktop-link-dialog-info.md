# Folio Desktop の同名リンク正規化と情報ポップアップ（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[crates/wiki-core](../../crates/wiki-core)

## 1. 変更

Folio Desktop 新シェルに、同名リンク選択の「今後もこのページを開く」によるリンク正規化と、`Ctrl+I` のメタ情報・プロパティのポップアップを e2c85f1（マージ dc384fb）で入れた。旧シェルが既定のままなのは変わらない。

### 1.1 同名リンク選択（design §9 / D-58）

- 候補行はページ名を出さず、本文の先頭で見分ける。行のクリック／`Enter` で開く。
- footer にチェックボックス1つ「今後もこのページを開く」を置き、`Space`／クリックで切り替え、開くたびにリセットする。
- チェック付きで開くと、クリックした本文リンクを `[[id:<hex>|<label>]]` に正規化する。見出しフラグメントは `id:<hex>#fragment` に保持し、ラベルは元の表示名を維持する。空ラベル `[[Dup|]]` も対応する。
- 正規化は1回の undo で戻り、dirty になって自動保存に乗る。
- 範囲がずれている・char 境界外・既に `id:`・コード／埋め込みブロック内では何もしない。
- `LinkActivation` に `source_id`（クリックしたリンクが属する文書の buffer）とクリック元のエディタ `EditorRef` を持たせ、埋め込み先のエディタからのリンクも正しいバッファ／エディタを編集する。
- コード／埋め込み内のリンクはクリックしても chooser を開かない。パネル余白クリックで閉じない。chooser は全キーを `prevent_default` する。

### 1.2 `Ctrl+I` のメタ情報・プロパティ（design §4 / requirements §8.1）

- 常設クロームを持たず、`Ctrl+I` でトグルするモーダルとして実装した。表示は読み取り専用。
- 表示する項目はタイトル・作成・更新・語数・タグ（`PageInfo.tags`、空なら `Summary.tags`）・別名（非空時のみ）・種類（`Summary::kind_label`）。
- `user.*` プロパティはローカルサーバの workspace RPC に露出が無く取得できないため、セクションごと省略する。
- `Esc`・スクリム／外クリックで閉じ、フォーカスをエディタへ戻す。モーダル中は全キーを `prevent_default` して背面の本文・タブ操作へ漏れない。
- ホームタブやアクティブページが無いときは開かない。既存の chooser／palette／calendar と優先順位を維持する。

## 2. 設計判断

- **チェックボックスの文言**: モックアップは「常に」だが、[design.md](../apps/folio/design.md) §9 の「今後もこのページを開く」に合わせた（実装は design に一致）。
- **正規化の単位**: クリックしたリンクの範囲を検証し、その1箇所だけを1回の undo で置き換える。範囲が古い・文字境界でない・既に `id:` のときは何もしない。コード／埋め込み内は対象外。
- **埋め込みとの統合**: 編集可能な埋め込みは参照先 `ContentId` の buffer と埋め込み自身のエディタを持つ。クリック元のエディタを `LinkActivation` に載せ、タブのエディタではなくクリック元を編集する。
- **フラグメントと空ラベル**: 正規化後も見出しジャンプを保つため、ターゲットの `#fragment` を `id:<hex>#fragment` に残す。ラベルは元の表示名を維持し、空ラベルでも対象を失わないよう core の inline parser を直した。
- **`Ctrl+I` の範囲**: ローカル RPC が返す workspace の情報だけで構成し、取得できない `user.*` は空の見出しも含めて出さない。モーダルは全キーを止め、ホーム／空タブでは開かない。

## 3. レビュー指摘と修正

- 埋め込み先のリンクを正規化するとタブ側のエディタを触っていた → `LinkActivation` に `source_id` とクリック元の `EditorRef` を持たせ、正しいバッファ／エディタを編集するよう修正した。
- フラグメント付きリンクの正規化で見出し指定が落ちる → `id:<hex>#fragment` に保持し、元の表示名をラベルに残すよう修正した。
- 空ラベル `[[Dup|]]` が正規化の対象にならない → `crates/wiki-core/src/inline.rs` の inline parser が空ラベルのリンクにも target を設定するよう修正した。
- コード／埋め込み内のリンクがクリックで chooser を開いていた → クリック判定でコード／埋め込みブロック内を除外した。
- `Ctrl+I` のモーダル中にキーが背面の本文・タブへ漏れる → モーダルで全キーを `prevent_default` するよう修正した。
- ホームタブやアクティブページ無しで `Ctrl+I` が空のポップアップを開いていた → その場合は開かないよう修正した。
- chooser のパネル余白クリックで閉じていた → 余白クリックでは閉じないよう修正した。

## 4. 残制限

- 通常クリックで候補を開くと、タブ置換により元ページの buffer が release されるため、直後に戻っても正規化の undo 履歴は残らない（背景タブで開いた場合は undo 可）。
- `user.*` プロパティ表示はローカルサーバの workspace RPC の拡張待ち。
- `Ctrl+I` の種類は `Summary::kind_label` の内部値（`page` / `snippet` 等）を含む。
- `Ctrl+I` はアクティブタブ（ホスト）の情報を表示し、埋め込み内の編集から開いた場合もホストの情報・ホストへのフォーカス復帰になる（制限として記録）。
- モックアップのチェックボックス文言は「常に」だが、design.md は「今後もこのページを開く」で実装は design に一致。

## 5. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: 209 passed / 1 skipped。
- `nix develop --command cargo nextest run -p harmion-wiki-server --locked`: 70 passed。
- `nix develop --command cargo nextest run -p harmion-wiki-core --locked`: 100 passed。
- `perl scripts/check-doc-links.pl`: リンク切れなし。

## 6. 参照

- 実装状況: [status.md](../apps/folio/status.md) §3
- 設計: [design.md](../apps/folio/design.md) §4・§9
- 要件: [requirements.md](../apps/folio/requirements.md) §8.1
- 計画と決定: [roadmap.md](../roadmap.md)（D-58・W-11）
