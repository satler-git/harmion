# Folio Desktop の IME preedit 抑制・ブレイクアウト・削除確認・添付画像（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し）・ローカル wiki-server / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[apps/wiki-server](../../apps/wiki-server)

## 1. 変更

Folio Desktop 新シェル（`--folio-shell`）に、IME preedit 中の再装飾抑止・広い要素のブレイクアウト・削除の確認ダイアログ・添付画像を入れた。実装は fd61565（マージ 43f77f2）と a415cc5（マージ 85b3e20）。旧シェルが既定のままなのは変わらない。

### 1.1 IME preedit 中の再装飾抑止（A）

- anti-webui の `EditorData.preedit` が pub で、`EditorRef::with(|e| e.preedit.is_some())` で判定できることを確認した。各 `editor_view` が直前の decorate 済み Row 列を保持し、`decorate_rows` は preedit 中は再解析せずキャッシュを返す。preedit が終わると再解析・再装飾する。
- フォーカス中の Edit/Editor の preedit を `focused_editor_in_preedit` で共通判定し、本文・埋め込み・表セル・タイトル・パレットの preedit 中はシェルのショートカットと Escape（埋め込みからの戻りを含む）を抑止する。
- preedit 中の外部更新・reload は workspace の写しを `pending_workspace` に保留し、50ms の settle タイマーで preedit 終了を待って install する。
- 残制限: 保留はタイマー待ちで最大約50ms遅延する。preedit 確定と外部更新の競合はクリーンバッファ更新として保留分が確定後に反映され、明示的コンフリクトにはしない。

### 1.2 ブレイクアウト（B）

- `document_row` の全幅ラッパの `on_resized` から `breakout = min(80, max(0, (幅-800)/2 - 24))` を計算する。
- `EditorOptions` に `breakout` を追加し、main editor のみ表・コード・埋め込み・Interpreter のブロックルートに負マージンと内側パディングを適用する。テキストの左端は 800px カラムを維持し、狭い窓では余白まで縮小する（上限 80px/側、960px）。
- 幅広画像は添付実装後に統合予定だったが、現状はカラム幅に収める。内容幅ではなく要素の型で固定する。

### 1.3 削除の確認ダイアログ（C）

- `Ctrl+I` の情報ポップアップ下部に控えめな「削除…」を置き、420px のモーダル確認を開く。警告アイコン1つ、「ページを削除」、対象タイトルは素のテキスト、「アプリ内では復元できません」、キャンセル／削除、×。Esc／スクリムで閉じてフォーカスを戻し、背面のキーを遮断する。
- `WikiSource::delete(id, rev)` を追加し、`LocalSource` は `delete` RPC を呼ぶ。
- 成功時は summaries から除去・titles 再構築・dirty／競合／保存予約の無効化を行い、flush せずタブを削除して隣タブへ切り替える。buffer を解放し、session を保存し、他タブの履歴から削除 id を掃除する。全 buffer を redecorate してメタを更新し、フォーカスを戻す。
- 409 は `current_rev` を採用し、無ければ workspace で rev を再取得して再試行できる。失敗時は「削除できませんでした」等をダイアログ内に表示する。
- 残制限: 削除の入口は `Ctrl+I` のアクティブページのみ。最後の1タブを削除すると空のセッションを保存するが、次回起動は先頭ページを開く。

### 1.4 添付画像（D、W-5）

- wiki-server の `Content` / `Summary` に `attributes`（`namespace` / `key` / `value`、任意 JSON、未知フィールド保持、空は省略）を追加した。
- `attachment_put` RPC を追加した。`name` / `media_type` / base64 の `data` を受け取り、SHA-256 CAS に保存して `kind` に `attachment` を含む Content を作る。属性は `attachment.hash` / `binding` / `name` / `media_type` / `size`、PNG/GIF/JPEG/WebP は `width` / `height`。上限は 10 MiB。同一 hash は既存 Content を再利用し `name` / `media_type` / `size` / `width` / `height` / `title` を更新する。
- `attachment_get` RPC を追加した。`attachment.hash` の有無で判定し、CAS を読み出して SHA-256 と `attachment.binding` を検証し base64 で返す。
- CAS は JSON ストアでは `<store>/attachments/<hash>`（0600、原子的書き込み）、メモリ backend はメモリ内、node backend は未対応。ソケットの1行上限を 16 MiB に引き上げた。store の lock を保持したまま fsync と base64 の encode/decode を行う制限がある。
- GUI の `WikiSource` に `attachment_put` / `attachment_get(id, expected_hash)` を追加した。受信バイトの SHA-256 を検証し、不一致はキャッシュせず失敗する。`Content` / `Summary` に `attributes` を追加し、未知フィールドを保持する。
- `![[id:<hex>]]` の解決先が `kind=attachment` なら、キャップ・閉じ線なしのインライン画像として描く（`ImageSource::Bytes`、カラム幅、`aspect_ratio` は属性 `width` / `height` から）。クリックで全画面ライトボックスを開く（スクリム・画像・ファイル名・閉じる。Esc／スクリム／閉じるボタンのみで閉じ、画像・ファイル名クリックでは閉じない。閉じたらフォーカス復帰）。平常時はファイル名を非表示にし、ホバー時のみ画像内側左下に出す。原本未到着はファイル名と再読み込みアイコンのみで、再試行できる。
- ファイルのドラッグ＆ドロップで `attachment_put` し、ドロップ位置に `![[id:<hex>]]` を1回の undo 可能な編集で挿入する（行中なら前後に改行を補ってブロック化）。失敗時はトップバーに短いエラー（「10 MiB を超えています」「対応していないファイルです」「ファイルを読み込めません」「添付を保存できません」）を出し、10 MiB 超は metadata で先に判定する。添付は編集バッファ化しない。
- 残制限: `Ctrl+V` の画像貼り付けは AntiWebUI に画像 clipboard API が無く不可（`WindowEvent::Paste` / `PlatformRequest::Paste` はテキストのみ）。生 `image/*` MIME のドロップは未配線（`text/uri-list` のファイルパスのみ）。幅広画像のブレイクアウトは未実装（カラム幅）。カードサムネイルは未設定（`Summary` からページ→画像の対応が取れない）。SVG の `width` / `height` は無し。node backend の添付は未対応（`attachment_put` / `attachment_get` は未対応エラー）。GUI の添付キャッシュはメモリのみ。ソケット行上限 16 MiB のメモリ／ロック影響がある。モックのドロップ中オーバーレイと Esc ヒントは未実装。D-20 は SQLite BLOB だが、ローカル wiki-server は `attachments/<hash>` ディレクトリ CAS（差として記録）。

## 2. 設計判断

- **preedit の判定をフォーカスノードに集約**: `DecorateContext` や `KeyboardEvent` に preedit が無くても、フォーカス中の Edit/Editor の `preedit` を直接見れば本文・埋め込み・表セル・タイトル・パレットを一括で扱える。各 `editor_view` の Row キャッシュで、装飾が消えないことを担保した。
- **外部更新は捨てずに待つ**: preedit 中に本文を差し替えると変換が壊れるため、読みを保留して settle タイマーで終了を待つ。保留中は古い表示のまま最大約50ms遅れるが、更新を取りこぼさない。確定との競合はクリーンバッファ更新として扱い、明示的な競合通知は出さない。
- **ブレイクアウトは型ベース**: 内容幅の計測に依存せず、表・コード・埋め込み・Interpreter のブロックルートだけを広げる。main editor に限定し、埋め込み内のブロックは広げない。幅は余白に合わせて縮み、上限は 80px/側。
- **削除は flush しない**: 削除が成功したページの buffer を保存経路に戻さないよう、dirty・競合・保存予約を無効化してからタブを閉じる。他のタブの履歴に残る削除 id も掃除し、リンク表示を更新する。
- **削除 409 は rev を回復して再試行**: サーバが新しい revision を持っているなら、同じ rev で叩き続けないよう `current_rev` を採用する。無い場合は workspace で再取得する。
- **添付は Content と CAS の分離**: 原本は SHA-256 の CAS、参照は `kind=attachment` の Content に持たせる。`binding` は Content ID とバイト列の組に domain separation を付けた SHA-256 で、別 Content への付け替えを検出する。
- **正規形は `![[id:<hex>]]`**: ドロップ挿入はタイトルやパスではなく id を使い、既存の埋め込み解析・解決にそのまま乗せるようにした。行中では前後に改行を補い、1回の undo で戻せる。
- **添付は編集バッファ化しない**: 画像は本文の埋め込み参照として扱い、編集対象の文書バッファを持たない。メタ情報は `Summary` の attributes から取り、一覧・カードへ将来つなげる形にした。
- **ローカル CAS は D-20 と差がある**: ノードは SQLite の BLOB だが、ローカル wiki-server はファイルシステムの `attachments/<hash>` に置く。ローカル開発用の差として記録する。

## 3. レビュー指摘と修正

- **削除 409 で同じ rev を繰り返す**: `current_rev` を採用し、無ければ workspace で rev を再取得して再試行できるようにした。
- **preedit 対象が本文だけだった**: フォーカス中の Edit/Editor を共通判定し、表セル・タイトル・パレットの変換中もシェルショートカットと Escape を抑止した。
- **削除後に他のタブが古い表示のまま**: 削除後に全 buffer を redecorate してメタを更新し、他タブの履歴から削除 id を掃除するようにした。
- **削除後に保存が走る可能性**: dirty・競合・保存予約を無効化し、flush せずにタブを閉じるようにした。
- **添付の挿入形がばらつく**: 正規形を `![[id:<hex>]]` に固定し、行中では前後に改行を補ってブロック化した。
- **attachment_get が壊れた原本を返す**: 受信バイトの SHA-256 と `attachment.binding` をサーバ・GUI の両方で検証し、不一致はキャッシュせず失敗させた。
- **10 MiB 境界の扱い**: metadata で先にサイズを判定し、読み込み前・送信前・サーバ側の各段で上限を守るようにした。
- **添付失敗が無言**: トップバーに「10 MiB を超えています」「対応していないファイルです」「ファイルを読み込めません」「添付を保存できません」の短いエラーを出すようにした。
- **ライトボックスのクリックで閉じる範囲**: 画像・ファイル名クリックでは閉じず、Esc／スクリム／閉じるボタンのみで閉じるようにした。閉じたらフォーカスを戻す。
- **同じ画像の再添付**: 同一 hash の既存 Content を再利用しつつ、`name` / `media_type` / `size` / `width` / `height` / `title` を最新の put に合わせるようにした。
- **未知属性の消失**: `attributes` と未知フィールドを `Content` / `Summary` の往復で保持するようにした。

## 4. 残制限

- IME preedit 中の外部更新／reload の保留は 50ms のタイマー待ちで最大約50ms遅延する。preedit 確定と外部更新の競合はクリーンバッファ更新として保留分が確定後に反映され、明示的コンフリクトにはしない。
- 削除の入口は `Ctrl+I` のアクティブページのみ。最後の1タブを削除すると空のセッションを保存するが、次回起動は先頭ページを開く。
- `Ctrl+V` の画像貼り付けは AntiWebUI に画像 clipboard API が無く不可。生 `image/*` MIME ドロップは未配線（`text/uri-list` のファイルパスのみ）。
- 幅広画像のブレイクアウトは未実装（カラム幅）。ブレイクアウトは表・コード・埋め込み・Interpreter のブロックルートのみで、`!{{ }}` の合成ブロックも対象外。
- ホームのカードサムネイルは未設定（`Summary` からページ→画像の対応が取れない）。
- SVG の `width` / `height` は無し。
- node backend の添付は未対応（`attachment_put` / `attachment_get` は未対応エラー）。
- GUI の添付キャッシュはメモリのみ。
- ソケット行上限 16 MiB のメモリ／ロック影響がある。CAS の書き込みは store の lock を保持したまま fsync し、RPC は base64 の encode/decode も lock 内で行う。
- モックのドロップ中オーバーレイと Esc ヒントは未実装。
- D-20 は SQLite BLOB だが、ローカル wiki-server は `attachments/<hash>` ディレクトリ CAS（差として記録）。

## 5. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server -p harmion-wiki-core --locked`: 432 passed / 1 skipped（2026-12-22。gui 252、server 80、core 100）。
- IME preedit は、装飾キャッシュが preedit 終了まで維持されること、表セル・タイトル・パレットの preedit 中にキーと Escape がシェルへ漏れないことをテストする。
- ブレイクアウトは、表・コードの幅と狭い窓での余白への縮小をテストする。
- 削除は、確認の表示・キャンセル／Esc／スクリム・失敗表示・409 の `current_rev` 採用と workspace 再取得・削除後の履歴掃除をテストする。
- 添付は、インライン画像とホバー時のファイル名・未到着の再試行・ライトボックス・ドロップ挿入と1回の undo・失敗表示・hash 不一致の拒否・重複 Content のメタ更新・10 MiB 上限・binding 検証をテストする。
- `perl scripts/check-doc-links.pl` でリンク切れが無いことを確認した。

## 6. 参照

- 実装状況: [status.md](../apps/folio/status.md) §1・§2・§3・§5
- 設計: [design.md](../apps/folio/design.md) §4・§5.1・§5.4・§9
- 計画と決定: [roadmap.md](../roadmap.md)（D-57・W-5・W-11）

## 7. 追記（2026-12-22 統合レビュー後の訂正）

統合レビューの修正（マージ 24562a8・e4b79fe、コミット a7c646a・6d7444f。詳細は [2026-12-22-folio-desktop-integrated-review.md](2026-12-22-folio-desktop-integrated-review.md)）で、この記録の次の記述は現状と異なる。

- preedit 中の外部更新・reload の保留は、install 時に dirty／`save_generation` を確認し、保留中の編集があれば破棄して上書きしない（`on_buffer_change` で `pending_workspace` を無効化する）。「preedit 確定と外部更新の競合はクリーンバッファ更新として保留分を反映する」は当時の記述で、現在は保留中の編集を守る。
- 添付は原本の CAS 登録と Content 作成を分離した。同一 hash でも既存 Content を再利用せず別 Content を作る。「同一 hash は既存 Content を再利用する」は当時の記述。寸法は実バイトから導出し、クライアント指定の `width` / `height` を無視する。
- CAS の I/O・hash・base64 は state mutex の外で行う（lock 内は Content の読み書きと永続化のみ）。「base64 の encode/decode も lock 内」は誤りで、decode も lock 外。CAS は hash 形式検証・小文字化・bytes の hash 一致検証・既存ファイルのサイズ／hash 検証と破損置換・ディレクトリ 0700・トラバーサル拒否を行う。
- `attachment_gc` RPC と CLI `wiki-server attachment_gc` を追加した（Content の `attachment.hash` 参照を走査し、未参照 hash のみ削除。即時削除はしない）。node backend の添付は `attachment_put` / `attachment_get` / `attachment_gc` が 501。
- GUI の添付キャッシュは hash 単独ではなく `(ContentId, hash)` キー＋LRU 上限8件にし、`resolve_embed` で bytes の SHA-256 と `attachment.binding` を検証する。一時読込失敗は rev=None でキャッシュし、status 復帰／refresh で再試行する。
- 幅広画像のブレイクアウトはその後実装済み（intrinsic width > 800px で最大 80px/側、狭い窓では縮小）。
- テスト数は gui 308 passed / 1 skipped、server/core/ffi 222 passed（server 90、core 115、ffi 17。2026-12-22、[status.md](../apps/folio/status.md) §7）。
