# テキストバッファとビューの設計

状態: 設計 / 対象: Folio Desktop（本文エディタ・マルチウィンドウ・合成編集） / 最終更新: 2026-12-29
正となる実装: [apps/wiki-gui](../../../apps/wiki-gui)（`ContentId` ごとの `DocumentBuffer`、複数ウィンドウ、`ViewState` の分離は [folio.rs](../../../apps/wiki-gui/src/folio.rs) に実装済み（W-12。マージ 9fd1870・コミット a09ac70）。深さ1–2の埋め込みのその場編集と共有バッファも実装済み。保存 worker と購読 worker・Step 0〜4 のデータ層契約は 2026-12-25 に実装済み（コミット 3b77b97・5ba418f・f6428b2 と Step 4）。共有 Undo/Redo とカーソル写像の一部は残る）

この文書は、Folio Desktop で「同じ Content が複数の面に同時に開かれ得る」ことを前提に、**本文テキストの正本をどこに置き、表示と編集の状態をどう分けるか**を決める。対象はネイティブの複数ウィンドウ、1ウィンドウ内のタブ、合成編集（埋め込みのその場編集）である。

Android の文書エディタは同じ規則の多くを既に実装している（[android-design.md](android-design.md) §10–§13、[status.md](status.md#4-android)）。この文書は Desktop の構造を定め、Android と共通の規則はそちらを正とする。

## 1. 何を避けるか

- **二重バッファによる自己競合**。同じ Content を2つの面で別々の本文として持つと、片方の保存がもう片方から見て外部更新になり、自分自身と競合する。
- **表示ごとの編集トークン**。面ごとに `edit_token` を持つと、保存の直列化が壊れる。
- **埋め込みの中身をホストへ複製すること**。ホストの本文が変わっていないのに競合が出る（D-19）。

## 2. 責務の分離

単一プロセス・マルチウィンドウとし、メモリ上に **`ContentId` ごとに 1 つだけ正本の編集バッファ**を持つ。各ウィンドウ・タブ・埋め込みブロックはテキストも編集トークンも所有せず、対象 `ContentId` を参照する**ビューポート状態だけ**を持つ。

| 層 | 単位 | 保持する状態 |
|---|---|---|
| `DocumentBuffer` | `ContentId` ごとに 1 | 本文テキスト（単一文字列）、`wiki-core` の解析結果キャッシュ、編集トークン（`edit_token` / `basis`）、dirty 状態とローカル下書き、送信中の保存状態（`request_id`・未回収フラグ）、Undo/Redo 履歴、競合状態 |
| `ViewState` | タブ／ウィンドウ／埋め込み箇所ごと | 参照する `ContentId`、カーソル位置と選択範囲、スクロール位置、ローカルの折りたたみ状態（箇条書きの fold・埋め込みの開閉）、IME 変換中（preedit）状態 |

保存・同期・整合性の正本は `DocumentBuffer` だけである。`ViewState` は同じ `ContentId` に何個でもぶら下がれる。

## 3. 文書1本モデルと埋め込みの境界

- 編集単位は**文書1本のプレーンテキスト**。見出し・箇条書き・表・コードフェンスなどのブロック構造は `wiki-core` による**描画用の派生解析結果**であり、ブロック単位で本文を分割して保持しない（D-30・[composition.md](composition.md) §5）。
- 表のセル編集、アウトライナー操作、埋め込みの解除などは、すべて同一の `DocumentBuffer` に対する**テキスト範囲の更新**として反映し、同一の Undo/Redo 履歴に積む。折りたたみ状態とスクロール位置は Undo の対象外。
- 埋め込み（`![[...]]` と `!` フェンス）の中身は、ホストページの `DocumentBuffer` に複製せず、**参照先 `ContentId` の `DocumentBuffer` へ直接バインドする**。埋め込み先を編集してもホスト側のバッファは dirty にならず、ホスト本文の保存も起こらない（D-19）。

現状（2026-12-24、W-12）: Desktop の Folio シェルは深さ1–2のページ・snippet 埋め込みでこの規則を実装している。タブと埋め込みは同じ `DocumentBuffer` を共有する。深さ3・フラグメント・自己／循環の埋め込みは読み取り専用で、深さ4以上は通常のリンクへフォールバックする。バッファは全ウィンドウのタブからの到達可能性で解放し、循環していても参照が 0 になれば解放する。

実装の形（W-12）:

- **`FolioCore` と `FolioState`**: プロセス共有の `FolioCore`（`Rc`）が source・summaries・status・titles・buffers・embed_revs・frecency・today/clock・interpreter_reruns・prefetch_pass・`closed_tabs`・全ウィンドウの tabs/active レジストリ・releasing を持つ。ウィンドウごとの `FolioState` は tabs/active・モーダル群・home_sort・フォーカス・エラー signal を持ち、`Rc<FolioCore>` を `Deref` する。`FolioState::new_window_state(core)` が独立したウィンドウ状態を作る。
- **`DocumentBuffer`**: 本文の `text` Signal・rev/dirty/save/conflict・links/outline/info・embed 解決キャッシュ・embed_views だけを持つ。本文エディタのハンドルは持たない。
- **`BufferView`**: `{ editor, host, cells }`。view_id（タブごと）で `DocumentBuffer.views` に保持し、最初のビューを primary として既存の `buffer.host/editor/cells` に残す（`Deref` で単一ウィンドウの既存の形を維持）。2つ目以降のウィンドウは別ハンドルを使う。埋め込み出現のパスは `{owner}@{view_id}/...` で、ウィンドウ間で衝突しない。
- **面ごとの状態**: fold はタブ固有の Signal、埋め込みの折りたたみは widget ローカル。`redecorate_all` / `in_preedit` / `clear_history` は全ビューを走査する。`all_view_handles` は `views` に登録中のものだけを返す。
- **ライフサイクル**: ウィンドウ／タブを閉じると、その view_id のハンドルと `@{view_id}/` の埋め込みビューだけを破棄し、他ウィンドウが参照する `DocumentBuffer` は残す。`discard_view` は全 buffer の views/embed_views から `@{view_id}/` を除去する。削除は全ウィンドウのタブ・履歴・`closed_tabs`・view に波及する。`document_row` のタブ不在フォールバックは view を登録しない。
- **Undo/Redo の残差**: 下記 §6 のとおり、共有 `DocumentBuffer` 側の文書全体の Undo は未実装である。anti-webui の Undo 履歴は `text_editor` ノード（`EditorRef`）単位で、`EditorData.undo` は private で、非記録 setter はない（vendored `anti-webui-core` で `EditorRef::undo` / `redo` は公開されたが、共有 Undo の土台にはなっていない）。共有 Signal に束縛された各エディタは他面の編集を programmatic sync として undo 履歴に記録するため、未編集の別ウィンドウで `Ctrl+Z` すると他ウィンドウの編集が戻る。`on_change` の重複通知自体は `DocumentBuffer.last_change` で処理を1回に抑えた（フレームワークの callback は発火する）。`DocumentBuffer` 側の共有 Undo は `Ctrl+Z` 横取り＋per-view undo 実装が必要で未実装。

### 3.1 未変換の `!` フェンスの遷移（W-10・C-8）

snippet へ変換される前のフェンスの本文はホストの本文の一部であり、**ホストの `DocumentBuffer` に属する**。事前に参照先用のバッファを作らない。フェンス内の編集はホストを dirty にし、ホストの Undo に積む。

抽出を伴う保存のあいだは、**対象フェンスの送信スナップショット**と、**通信中に発生したフェンス内の追い打ち差分（`local_delta`）**を分けて追跡する。

- **失敗・オフライン**: 未変換・dirty のまま維持する。同じ `request_id` で再試行し、結果を回収する。
- **成功**: ホスト上の対象範囲を埋め込み参照へ置換し、新しい `ContentId` の `DocumentBuffer` にバインドする。フェンス外の編集はオフセットを追従させ、フェンス内の `local_delta` は新しい snippet のバッファへ引き継いで即 dirty にする（二重抽出と入力のロストを防ぐ）。置換時にカーソルがフェンス内のオフセット `k` にあった場合は、フォーカスを埋め込み先のオフセット `k` へ移す。
- **フェンス→参照の置換は Undo の対象外**とする。Undo で戻すと孤立した snippet と二重抽出を生むため。

## 4. 複数ビューの同期

- 同じ `ContentId` が複数の面（別ウィンドウ同士、ページ内に複数出現する同一の埋め込み、埋め込み表示と通常タブ表示）に開かれている場合、1つの面での編集は共有 `DocumentBuffer` を更新し、**他のすべての面へ即座に反映する**。
- 他の面で挿入・削除が起きたとき、別の面が持つカーソル位置と選択範囲のオフセットは変更範囲に応じて追従させる。ただし**他の面のフォーカスを奪わず、スクロール位置も勝手に動かさない**。
- 描画は `wiki-core` の解析結果を面ごとに持ってよいが、解析の入力は常に共有バッファの本文である。

### 4.1 カーソルと選択の写像

範囲 `[start, end)` を長さ `new_len` に置換する（`delta = new_len - (end - start)`）。他の面の `anchor` / `head` の各端点 `pos` は、次の規則で独立に写像する。

| 条件 | 写像後 |
|---|---|
| `pos <= start` | `pos` |
| `pos >= end` | `pos + delta` |
| `start < pos < end` | `start + new_len`（挿入末尾。削除なら `start` と一致） |

最終位置は必ず本文の有効範囲内に収め、**書記素クラスタの境界へ丸める**。2026-12-23 に `third_party/anti-webui-core` の写像を書記素クラスタ境界対応にした（結合文字や絵文字の途中にカーソルは入らない）。

### 4.2 IME 変換中の保護

ある面で IME 変換が進行している（preedit 中）間は、その面で再解析と装飾の切り替えによるテキストの書き換えを行わない（[android-design.md](android-design.md) §13）。変換中の範囲は素のまま描き、同じ行の確定済みの文字の見た目も変えない。購読 `changes` は Content ごとに最新の1件だけ保留し、変換終了後に適用する。

## 5. 保存・購読・競合

- **自己競合の防止**: アプリ内の複数ウィンドウ・複数埋め込みで同じページを編集しても正本バッファが 1 つであるため、**単一の `edit_token` 系列で直列に保存**される。
- **先行保存の回収**: 結果が未確定の保存（通信断・応答待ち）が残っている間は次の本文を送らない。同じ `request_id` で先行保存の結果を回収し、`edit_token` を更新してから次を送る。
- **自分の保存エコーの識別**: 購読通知の `body_update_id` と自身が保存した `update_id` を照合する。自分の保存通知を外部競合として誤検知せず、新しい入力を古い版で巻き戻さない。
- **外部更新の非破壊性**: `DocumentBuffer` が dirty の状態で別端末からの更新が届いても、編集中の本文と `edit_token` を勝手に上書きしない。競合を検知した Content は自動保存を停止し、解決はノードアプリの画面へ渡す（D-42・C-11）。
- 保存の主体は `ViewState` ではなく `DocumentBuffer` である。どの面から編集されても、保存の単位と順序は同じになる。

2026-12-25 の実装（Step 0〜4）:

- **保存契約**: server は `save_batch` を全 Operation の検証後に1トランザクションで確定し、受領結果と変更ログに同じ `sequence` を付ける。GUI は `request_id` / `edit_token` / `basis` を WritePlan に固定し、送信と待機を保存 worker で行う。結果不明は同じ `request_id` の同一計画を再送し、受領結果より前に購読エコーが届いても本文・basis を先に動かさず、受領結果または回収を待つ。
- **購読**: GUI は専用の購読 worker で `subscribe` → `snapshot_begin/chunk/end` → `resume` ループを回し、プレーンなイベントだけをチャネルで UI スレッドへ渡す。UI スレッドは `sequence` と Content ごとの適用位置を持ち、既知の古いイベントを無視する。同じ `sequence` の複数 Content は1つの確定単位として一覧・リンク索引・開いている全ビューへ反映する。
- **スナップショット**: `snapshot_begin` 〜 `snapshot_end` のチャンクは仮領域に溜め、終了時に基準 `sequence` とともに一括公開する。途中で未確定内容を一覧や開いているバッファへ出さない。
- **エコーと順序**: 自分の保存は `sequence`・`update_id`・`body_update_id`・WriteLog で識別する。受領結果と購読エコーの順序が確定している場合は保存確定として扱い、Undo 履歴を消さず、古いエコーで本文や basis を巻き戻さない。未確定の保存がある Content の変更は保留し、受領結果または再送の回収後に処理する。
- **外部更新**: clean なバッファは本文・タイトル・basis を採用して Undo を消す。dirty なバッファは本文を保ち、自動保存を止めて競合へ移る。削除は一覧・リンク索引から除くが、開いているタブの本文は消さず編集を止めて通知する。
- **IME**: preedit 中の Content 更新は Content ごとに最新の1件だけ保留する。追加の版が来たら上書きし、変換終了時に clean なら反映、dirty なら下書き優先で競合にする。
- **カーソルとフォールバック**: カーソルは接続先（source identity）と購読条件のキーで保存し、オフライン本文キャッシュとは別管理にする。`reset_required` でカーソルと basis を破棄して新しい初期スナップショットを待つ。購読非対応 server では `watch` または明示 refresh にフォールバックし、編集・保存は継続する。

### 5.1 外部更新（dirty でないとき）

自分の保存エコーでない更新が届き、`dirty == false` の場合は次を行う。

- 本文と `edit_token` を更新し、差分から**すべての面のカーソル・選択・スクロールを追従**させる（§4.1 の規則）。
- **Undo 履歴をクリアする**。他端末の編集を手元の Undo で巻き戻せると事故になるため。
- **IME 保護**: `dirty == false` でも、アクティブな面が preedit 中なら画面の置換を保留する。変換の確定後に、保留していた更新を競合として捌くか、dirty 側を優先するかを決め、**未確定の入力を失わない**ようにする。

## 6. Undo/Redo

- 履歴は `DocumentBuffer`（`ContentId`）に持つ。各エントリは**操作元の `view_id`** と**前後の範囲**を記録する。
- 面 B で Undo して面 A の編集を取り消す場合、**面 B のカーソルをその復元位置へ移して変化を視認できるようにする**。他の面のフォーカスとスクロールは奪わない。
- 参照カウントが 0 になり、フラッシュが完了してバッファを解放するときは **Undo 履歴も破棄する**。タブの復帰はタブ履歴（`Ctrl+Shift+T`）で扱い、Undo 履歴の復元はしない。

現状（2026-12-22、W-12）の差分: 仕様は履歴を `DocumentBuffer` に1つ持ち、各エントリを操作元の `view_id` に帰属させ、面 B の Undo では面 B のカーソルを復元位置へ移し、他面のフォーカス／スクロールを奪わず、参照0で履歴を破棄する。Desktop の Undo は依然として `text_editor` ノード単位で、タブと埋め込み箇所ごとに独立している。共有 `DocumentBuffer` の文書全体の履歴にはならず、同じ `ContentId` を複数の面で開いても Undo は面をまたがない。anti-webui の Undo 履歴は `EditorRef` 単位で、`EditorData.undo` は private で、非記録 setter はない（vendored `anti-webui-core` で `EditorRef::undo` / `redo` は公開されたが、共有 Undo の土台にはなっていない）。共有 Signal に束縛された各エディタは他面の編集を programmatic sync として undo 履歴に記録するため、未編集の別ウィンドウで `Ctrl+Z` すると他ウィンドウの編集が戻る（具体例: 面 A で編集したあと、面 A を触っていない別ウィンドウの面 B で `Ctrl+Z` すると面 A の編集が取り消される）。`on_change` の重複通知自体は `DocumentBuffer.last_change` で処理を1回に抑えた（フレームワークの callback は発火する）。共有 Undo は `Ctrl+Z` 横取り＋per-view undo 実装が必要で未実装。埋め込み先のタイトル編集は Undo の対象外。

## 7. スレッドモデル

- 原則として**単一の UI スレッドと `signal`** に固定する。通信・永続化・画像のデコードなど重い I/O だけを別スレッドへ逃がし、チャネル経由で UI スレッドへ返す。保存 worker と購読 worker は `DocumentBuffer` や signal を保持せず、`WritePlan` / `WriteReceipt` / `Content` / `Summary` などのプレーンな値だけをやり取りする。
- 文字列の更新、Undo の記録、再解析、すべての `ViewState` のカーソル追従を**単一スレッド上で原子的に**実行する。これでデッドロックと、中間状態での境界パニックを避ける。
- バックエンドの制約で別ウィンドウ・別スレッドが必要になった場合は、`shared_signal` で直接競合させるのではなく、**バッファを所有する単一スレッド（Actor）へ更新を直列化する**。

## 8. ウィンドウ・タブのライフサイクル

- 同じウィンドウ内で既に開いているページへのリンクを開いた場合は、**既存のタブへフォーカスを移す**。
- 別ウィンドウで開いた場合は、**新しい `ViewState` を作って同じ `DocumentBuffer` に紐づける**。
- タブやウィンドウを閉じるときは、その `ViewState`（`BufferView` と `@{view_id}/` の埋め込みビュー）だけを破棄する。
- `DocumentBuffer` の参照カウント（紐づく `ViewState` と埋め込み表示を含む）が 0 になっても、**未保存の変更や送信待ちがある間は破棄しない**。フラッシュ（保存、またはローカル下書きの永続化）が完了してから解放する。
- 起動時は最後のウィンドウを復元し、閉じたタブとウィンドウの履歴（`Ctrl+Shift+T`）を永続化する。復元の単位は `ViewState` であり、`DocumentBuffer` は必要になった時点で作る。W-12 で `SessionFile.windows`（複数ウィンドウ）と `closed_tabs`（上限50件）を永続化し、旧 `tabs`/`active` も後方互換で読む。最初のウィンドウは同期復元、残りは layout 内で `open_window` して復元する。`SessionWindow` は安定した `id: u64` を持ち、`SessionClosedTab` / `ClosedTab` は `window_id: Option<u64>` を永続化する。旧シェルは 2026-12-24 に削除した。`SessionFile` の旧 `tabs`/`active` は後方互換で読む。
- ウィンドウは閉じる順序を問わず独立して閉じられ、最後のウィンドウを閉じるとアプリが終了する。`anti-webui-app` 0.1.0 を `third_party/anti-webui-app` に vendoring し、workspace の `[patch."https://github.com/bea4dev/AntiWebUI"]` で差し替えて、最初のウィンドウの終了で全ウィンドウを閉じる runner の特別扱いを削除した。非最後のウィンドウは自分のタブと到達可能な埋め込みだけを flush し、最後のウィンドウは全 buffer を flush する。
- `Ctrl+Shift+T` は閉じたタブを元のウィンドウへ戻す。元のウィンドウがまだ開いていればそのウィンドウのタブとして復元してフォーカスし（別ウィンドウならそのウィンドウの tabs/active signal を更新）、元のウィンドウが存在しなければ同じ `window_id` で新しいウィンドウを作って復元する。古いキャッシュの `window_id` なしエントリは現在のウィンドウに戻す。
- `Shift`＋クリック（`LinkGesture::NewWindow`）でも heading fragment を適用する。`open_with_gesture_fragment` が Current と NewWindow の両方で `#fragment` を適用し、新ウィンドウは `pending_fragment` に設定してレイアウト／エディタのマウント後にジャンプする。同名リンクの chooser も fragment を保持し、選択後に適用する。

## 9. Android との関係

Android のエディタは「文書1本・ブロックは派生・表はセル直接編集・埋め込みは参照先をその場で編集・下書きはページごとに永続化」で既に実装済みである（[android-design.md](android-design.md) §10–§13）。Desktop がこの文書で足すのは次の2点だけで、他は同じ規則を共有する。

- **1プロセスに複数の面がある**ことによる同期（§4）とライフサイクル（§8）。
- **`ContentId` ごとのバッファ**をプロセスに置くことによる保存の直列化（§5）。Android はページごとの下書きと編集トークンで同じことを実現している。

## 10. 参照

- 要件: [requirements.md](requirements.md) §8（UI/UX）、§9（編集面の選択）
- 合成編集: [composition.md](composition.md)（D-19・D-31・D-32・D-34・D-35）
- Android の共通規則: [android-design.md](android-design.md) §10–§13
- 保存と競合: [roadmap.md](../../roadmap.md) の D-33・D-42、[status.md](status.md) の「できないこと」
- 実装状況: [status.md](status.md)
