# Folio Desktop の複数ウィンドウと本文バッファ（W-12）（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（複数ウィンドウ・本文バッファ・ViewState） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)

## 1. 変更

Folio Desktop の新シェルに W-12（複数ウィンドウと本文バッファ／`ViewState` 分離）を入れた（マージ 9fd1870、コミット a09ac70）。実装は `apps/wiki-gui/src/folio.rs`・`source.rs`・`state_ops.rs` で、この記録の追加と設計文書への反映ではコードを変えていない。

### 1.1 実装内容

- `FolioCore`（`Rc`、プロセス共有: source, snapshot, summaries, status, titles, buffers, embed_revs, frecency, today/clock, interpreter_reruns, prefetch_pass, closed_tabs, 全ウィンドウの tabs/active レジストリ, releasing）と、ウィンドウごとの `FolioState`（tabs/active, chooser/palette/calendar/info/delete/lightbox, home_sort, focus/last_editor_focus/pending_fragment, root/status_dot/add_button, エラー signal, pending_windows）に分離した。`FolioState` は `Rc<FolioCore>` を持ち `Deref` で既存参照を維持する。`FolioState::new_window_state(core)` で独立ウィンドウを生成する。
- `DocumentBuffer` は本文 `text` Signal・rev/dirty/save/conflict・links/outline/info・embed 解決キャッシュ・`embed_views` のみ。本文エディタハンドルは `BufferView { editor, host, cells }` を view_id（タブごと）で `views` に保持する。最初のビューは primary として既存の `buffer.host/editor/cells` を維持し、2つ目以降のウィンドウは別ハンドルを使う。埋め込み occurrence path は `{owner}@{view_id}/...`。fold はタブ固有 Signal、埋め込み折りたたみは widget ローカル。`redecorate_all` / `in_preedit` / `clear_history` は全ビューを走査する。
- バッファ解放の到達可能性は `FolioCore` の全ウィンドウ tabs から判定する。ウィンドウ／タブを閉じるとその view_id のハンドルと `@{view_id}/` 埋め込みビューだけを破棄し、他ウィンドウが参照する `DocumentBuffer` は残す。
- 複数ウィンドウ: `Shift`＋クリック（`LinkGesture::NewWindow`）で `open_window` を呼び新ウィンドウを開く。新ウィンドウは独立したタブ・履歴・モーダル・フォーカスを持ち、`DocumentBuffer` は共有する。未解決リンクは新ウィンドウで作成し、同名候補は chooser の gesture を維持する。
- 閉じたタブ履歴: `ClosedTab { id, title, kind }` を core 共有の `closed_tabs` に保持し、`SessionFile.closed_tabs` に永続化する（上限50件）。`Ctrl+Shift+T` は現在ウィンドウで新しいタブとして復元し、既に開いていればフォーカスする。複数ウィンドウで閉じたタブも戻せる。
- 起動時復元: `SessionFile` に `windows: Vec<SessionWindow>` を追加し（旧 `tabs`/`active` も後方互換で読む）、最初のウィンドウは同期復元、残りは layout 内で `open_window` して復元する。`closed_tabs` も復元する。snapshot モードは従来どおりセッションを無視する。最後のウィンドウを閉じる場合はそのウィンドウのタブを `SessionFile` のフォールバックとして保存する。
- ウィンドウ close: `on_close_request` → `close_window`。非最後のウィンドウは自分のタブ＋到達可能な埋め込みのみ flush し（他ウィンドウの保存失敗で閉じられない）、最後のウィンドウは全 buffer を flush する（runner が残りウィンドウを伴って終了する制約）。そのウィンドウのタブを `closed_tabs` に記録し、view ハンドルを破棄、core から window 登録解除、到達不能バッファを解放し、session を保存する。最後のウィンドウを閉じるとアプリが終了する。
- 削除は全ウィンドウのタブ・履歴・`closed_tabs`・view に波及する。`discard_view` は全 buffer の views/embed_views から `@{view_id}/` を除去し、`all_view_handles` は `views` に登録中のものだけを返す。`document_row` のタブ不在フォールバックは view を登録しない。旧シェル `state_ops` は既存 session の `windows`/`closed_tabs` を保持して保存する。

### 1.2 テスト

- `harmion-wiki-gui`: 327 passed / 1 skipped（`nix develop --command cargo nextest run -p harmion-wiki-gui --locked`。1件は実 Neovide を開く）。
- `harmion-wiki-server` 90・`harmion-wiki-core` 115・`harmion-folio-ffi` 17 の合計 222 passed / 0 skipped（`nix develop --command cargo nextest run -p harmion-wiki-server -p harmion-wiki-core -p harmion-folio-ffi --locked`）。
- W-12 のテストは、共有 `DocumentBuffer` と独立した `BufferView`、ウィンドウごとのタブ・履歴・モーダル、`Shift`＋クリックの新ウィンドウ（解決済み・未解決）、`Ctrl+Shift+T` の復元とフォーカス、閉じたタブ履歴の共有・上限・再起動後の復元、ウィンドウ close の flush・view 破棄・session 保存、別ウィンドウの保存失敗の非阻害、起動時の複数ウィンドウ復元、削除の全ウィンドウ波及、別ウィンドウのカーソル写像（削除・置換・末尾追加・結合文字／絵文字の char boundary 丸め）、埋め込み view の掃除、旧 session の後方互換、`on_change` の重複通知と undo の残差を固定する。

## 2. アーキテクチャ

### 2.1 `FolioCore`（プロセス共有）

`Rc<FolioCore>` として全ウィンドウが共有する。source・snapshot・summaries・status・titles・buffers（`ContentId` → `Rc<DocumentBuffer>`）・embed_revs・frecency・today/clock・interpreter_reruns・prefetch_pass・`closed_tabs`・全ウィンドウの tabs/active レジストリ（`WindowRegistry`）・releasing を持つ。バッファの到達可能性と削除の波及はここを見る。

### 2.2 `FolioState`（ウィンドウごと）

1ウィンドウ分の tabs/active・chooser/palette/calendar/info/delete/lightbox・home_sort・focus/last_editor_focus/pending_fragment・root/status_dot/add_button・エラー signal・pending_windows を持つ。`Rc<FolioCore>` を `Deref` し、既存の参照を維持する。`new_window_state(core)` が独立ウィンドウを作る。

### 2.3 `DocumentBuffer` と `BufferView`

`DocumentBuffer` は本文の正本（`text` Signal）と保存・競合・メタデータ・埋め込みキャッシュだけを持ち、本文エディタのハンドルは持たない。表示ごとのハンドルは `BufferView { editor, host, cells }` で、view_id（タブごと）で `views` に保持する。最初のビューは primary として `Deref` から既存の `buffer.host/editor/cells` に見え、2つ目以降は別ハンドルになる。埋め込み出現のパスは `{owner}@{view_id}/...` で、`discard_view(view_id)` が `@{view_id}/` の埋め込みビューを全 buffer から除去する。`all_view_handles` は `views` に登録中のものだけを返す。

### 2.4 ライフサイクル

- ウィンドウ／タブを閉じる: その view のハンドルと埋め込みビューだけを破棄し、他ウィンドウが参照する `DocumentBuffer` は残す。
- バッファ解放: `FolioCore` の全ウィンドウ tabs から到達不能になったとき。循環していても参照が 0 になれば解放する。
- ウィンドウ close: 非最後は自分のタブと到達可能な埋め込みだけを flush、最後は全 buffer を flush。flush 失敗では閉じない。閉じたタブは `closed_tabs` に記録し、session を保存する。
- 起動時復元: `SessionFile.windows` の最初のウィンドウを同期復元し、残りを layout 内で `open_window` する。旧 `tabs`/`active` は1ウィンドウとして後方互換で読む。

## 3. レビュー指摘と修正

### P0（複数ウィンドウで壊れる・データを失う）

- **バッファ解放が単一ウィンドウ前提だった**: 解放判定を `FolioState` の tabs ではなく `FolioCore` の全ウィンドウ tabs からの到達可能性にした。ウィンドウ／タブを閉じても他ウィンドウが参照する `DocumentBuffer` を残す。
- **view ハンドルの破棄と再利用**: 閉じたタブ／ウィンドウの view_id のハンドルと `@{view_id}/` 埋め込みビューだけを破棄し、`discard_view` を全 buffer の views/embed_views に波及させた。`all_view_handles` は `views` に登録中のものだけを返し、破棄済みの primary ハンドルを渡さない。`document_row` のタブ不在フォールバックは view を登録しない（消える行のために view を作らない）。
- **ウィンドウ close の flush 範囲**: 非最後のウィンドウは自分のタブと到達可能な埋め込みだけを flush し、他ウィンドウの保存失敗で閉じられないようにした。最後のウィンドウは全 buffer を flush する（runner が残りウィンドウを伴って終了する制約）。最後のウィンドウのタブは `SessionFile` のフォールバックとして保存する。
- **削除の波及**: 削除を全ウィンドウのタブ・履歴・`closed_tabs`・view に波及させた。
- **旧シェル保存による上書き**: 旧シェル `state_ops` は既存 session の `windows`/`closed_tabs` を保持して保存するようにした。

### P1（ウィンドウごとの動作・履歴・重複処理）

- **2つ目以降のウィンドウの操作**: フォーカス・見出しジャンプ・添付挿入がそのウィンドウの `BufferView` を使うようにした。新ウィンドウで読み込んだページのタイトル・kind は `saved_title`/`saved_kind` から復元する。
- **`on_change` の重複通知**: 他面の編集による programmatic sync で発火する `on_change` を `DocumentBuffer.last_change` で1回に抑え、`save_generation` が二重に進まないようにした（フレームワークの callback 自体は発火する。Undo の残差は §4）。
- **閉じたタブ履歴**: `closed_tabs` を全ウィンドウ共有にし、同じ id の再記録は末尾へ移動、上限50件、`SessionFile.closed_tabs` に永続化した。`Ctrl+Shift+T` は既に開いていればフォーカスし、そうでなければ新しいタブとして復元する。
- **起動時復元**: `SessionFile.windows` を追加し、旧 `tabs`/`active` の後方互換、snapshot モードでの無視、複数ウィンドウの復元を入れた。
- **埋め込みパスの衝突**: occurrence path に view_id を含め（`{owner}@{view_id}/...`）、複数ウィンドウの同じページの埋め込みがエディタハンドルを共有しないようにした。

## 4. 残制限

- **Undo/Redo（[text-buffer.md](../apps/folio/text-buffer.md) §6）は未達**: anti-webui の Undo 履歴は `text_editor` ノード（`EditorRef`）単位で、`EditorData.undo` は private、公開 API は `set_text` / `replace` のみで非記録 setter がない。共有 Signal に束縛された各エディタは他面の編集を programmatic sync として undo 履歴に記録するため、未編集の別ウィンドウで `Ctrl+Z` すると他ウィンドウの編集が戻る。`on_change` の重複通知自体は `DocumentBuffer.last_change` で処理を1回に抑えたが、フレームワークの callback は発火する。`DocumentBuffer` 側の共有 Undo は `Ctrl+Z` 横取り＋per-view undo 実装が必要で未実装。
- **カーソル写像（§4.1）の残差**: anti-webui の `replace` は置換範囲内／末尾を挿入末尾へ寄せ、`set_text` の差分境界は char boundary 丸め（書記素クラスタ境界ではない）。削除・範囲置換・末尾追加・結合文字／絵文字の実挙動はテストで固定した。
- **anti-webui runner の終了制約**: プログラムの「最初のウィンドウ」が閉じると残りの全ウィンドウも閉じて終了する（コード内コメントの主張、実機未検証）。このため「先に開いたウィンドウを、他が残っている状態で閉じる」と他ウィンドウも終了する（最後のウィンドウを閉じたときの終了は満たす）。完全な任意順序のウィンドウ管理には runner 側変更が必要。
- **`Ctrl+Shift+T` のフォーカス**: 別ウィンドウで開いているタブを戻す場合は、そのウィンドウへフォーカス移動せず現在ウィンドウに新しいタブとして開く。
- **heading fragment**: `Shift`＋クリック（NewWindow）の heading fragment ジャンプは Current のみ適用（新ウィンドウでは未適用）。
- **旧シェルとの session 併存**: 旧シェル保存時は `windows`/`closed_tabs` を保持するが、旧シェルの `tabs`/`active` は新シェルの `windows` 優先復元に負ける場合がある。
- **範囲外**: W-4 購読は別項目で未着手。W-10/C-8 の未変換フェンス遷移は範囲外。

## 5. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: gui 327 passed / 1 skipped。
- `nix develop --command cargo nextest run -p harmion-wiki-server -p harmion-wiki-core -p harmion-folio-ffi --locked`: 222 passed / 0 skipped（server 90、core 115、ffi 17）。
- `perl scripts/check-doc-links.pl` でリンク切れが無いことを確認した。

## 6. 参照

- 実装状況: [status.md](../apps/folio/status.md) §1・§3・§5・§7
- 設計: [design.md](../apps/folio/design.md) §3
- 本文バッファ: [text-buffer.md](../apps/folio/text-buffer.md) §2–§8
- 計画と決定: [roadmap.md](../roadmap.md)（D-52・W-11・W-12）
- 先行記録: [2026-12-22-folio-desktop-integrated-review.md](2026-12-22-folio-desktop-integrated-review.md)
