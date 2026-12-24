# Folio Desktop の設計

状態: 設計 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-23
正となる実装: [mockups/folio-desktop](../../../mockups/folio-desktop)（Elyx の設計。実装後は [apps/wiki-gui](../../../apps/wiki-gui)）

この文書は、現行の `apps/wiki-gui`（閲覧と外部 Neovim での編集）を**作り直す**設計である。画面の正本は Elyx のモック（[mockups/folio-desktop](../../../mockups/folio-desktop)）とし、この文書は判断と規則を持つ。2026-12-23 以降は実UIスクリーンショット評価のフィードバックをモックより優先し、モック未追随の差分は §12 に記録する。本文テキストの正本をどこに置くかは [text-buffer.md](text-buffer.md) を正とする。

## 1. 決定の要約

| ID | 決定 |
|---|---|
| D-51 | 読み書きは「**開いたら編集状態**」。読み面と編集ボタンを持たない。常設のクローム（左サイドバー・常設目次・右インスペクタ・下部ステータスバー）を置かない。外部 Neovim は**任意の副経路**とし、niri のウィンドウグループ・レイアウトプリセット・双方向フォーカス同期を要件から外す |
| D-52 | **1プロセス複数ウィンドウ**。開き方はブラウザ準拠の3系統（そのまま＝現在のタブ、`Ctrl`/`Cmd`＋クリック＝裏タブ、`Shift`＋クリック＝新しいウィンドウ）。中クリックは X11 のプライマリ選択の貼り付けに任せる（AntiWebUI が中押しで貼り付けるため、既知の逸脱）。タブが1枚のときはタブバー・戻る/進む・`+` を出さず高さだけ予約する。起動時は最後のウィンドウを復元し、`Ctrl+Shift+T` の履歴を永続化する |
| D-53 | 本文の正本は **`ContentId` ごとに1つの `DocumentBuffer`**、表示は `ViewState`。詳細は [text-buffer.md](text-buffer.md) |
| D-54 | `Ctrl+K` は**1本のリスト**（セクション分けをしない）。空入力は Frecency 順＋日付のデイリー行（`Ctrl+D`）、作成は完全一致がないときだけ（`Ctrl+Enter`）、設定は「設定」検索時のみ、見出しジャンプは `#` または `Ctrl+Shift+O`。検索結果の専用画面は作らない |
| D-55 | ホーム（`Ctrl+T` の一時タブ）と本文下のリンク・2-hop 領域は、**同じ全幅6列の正方形寄りカードグリッド**を使う。リンクは直リンクとバックリンクをフラットに混在させ、2-hop は1列目をタイトル専用のアンカーカードにする |
| D-56 | 埋め込みの下端は**1px の閉じ線**（空帯を作らない）。折りたたみは上キャップ左端のトグルに一本化。ラベルは snippet の形式・言語のみ。**深さ上限は警告をやめ、通常のリンクへフォールバック**する |
| D-57 | 添付画像は本文に**インライン**（幅広はブレイクアウト、クリックで全画面拡大、挿入は `Ctrl+V` とドラッグ＆ドロップ）。Interpreter の結果は埋め込みと同系統の静かな枠とし、**エラーも強調しない** |
| D-58 | 書式は**ツールバーを持たず auto-surround**（選択中に `*` `` ` `` `[` を入力すると記号で囲む）。同名リンクの候補はページ名を出さず、**作成が古い順**（同時刻は Content ID 昇順）に並べる |
| D-59 | 配色は **OKLCH ベースの低彩度ダーク**（21トークン、本文と主要 UI は AA 4.5:1 以上）。フォントは本文が IBM Plex Sans JP、コードが Monaspace Argon |
| D-60 | アクセシビリティ（AT-SPI ブリッジ）は当面対象外。`wiki/workspace`（要件 §16 の Q18）は採らない |

## 2. フレームワーク

**AntiWebUI を継続する。** 実機（niri + fcitx5）で同梱の `markdown_editor` を動かし、Live Preview の描画と日本語 IME に問題が無いことを確認した。エディタの土台が既にあり、表のセル編集と wiki 記法の decorate を自前で足すだけで済む。

検討した代替と不採用の理由:

- **gpui**（Zed）: 供給と AT-SPI は優れるが、Live Preview のエディタが再利用可能な形で存在せず、バッファ・行マップ・装飾をゼロから書くことになる（1〜数人月）。本アプリの中心が編集である以上、この差は大きい。
- **Tauri**: CodeMirror 6 は Live Preview の実績があるが、**WebKitGTK の IME に未修正の上流バグ**が残る（変換ウィンドウの位置 `tauri#11412`、変換中の削除 `WebKit#82675` など）。こちらが直せないリスクを抱える。

既知の穴（作り直しでも残る）:

- AT-SPI ブリッジが無い（D-60 で当面対象外）。
- 見出しアンカーが private。目次や見出し連動は自前で分割する。
- メディアクエリと Grid レイアウトが無い（幅の分岐は `on_resized` と signal、格子は flex の入れ子で組む）。
- フレームワークはテーマの一括トークンを持たない。アプリ側の [folio_theme.rs](../../../apps/wiki-gui/src/folio_theme.rs) が 21 トークンと `Theme` の対応を持つ（D-59）。

## 3. ウィンドウとタブ

- 単一プロセスで複数ウィンドウを管理する。同じ `ContentId` を複数の面で開ける（[text-buffer.md](text-buffer.md)）。
- ページを開く操作は3系統。そのままクリック／`Enter` は現在のタブ、`Ctrl`/`Cmd`＋クリックは現在のウィンドウの裏タブ、`Shift`＋クリックは新しいウィンドウ（`LinkGesture::NewWindow` → `open_window`。W-12 で実装済み）。中クリックは X11 のプライマリ選択の貼り付けに任せる（AntiWebUI が中押しで貼り付けるため）。「既に開いている別ウィンドウへタブを積む」操作は持たない。
- タブが1枚のときは**タブバー・戻る/進む・`+` を描かない**。上端 42px（うち上に 2px の余白）は予約し、レイアウトシフトを起こさない。上端の予約領域にポインタが乗ったときだけ戻る/進むを出し、外れてから 0.5 秒は残す。
- タブバーは高さ 42px（上 2px 余白）。タブは高さ 36px・最小 100px・最大 180px、タイトルは 13px SemiBold。閉じる `×` はアクティブなタブでは常時、非アクティブではホバー時のみ出す。タブ内部は左右両端揃え（`justify-between`）にし、タイトルは左12px、閉じるボタン（28px、縮小しない）は右10pxに固定する。短いタイトルで最小幅100pxになっても右側に空白が偏らない。戻る/進む/`+` は 36×36px のアイコンボタン。`+` はタブ列の直後に置く。
- 同じウィンドウで既に開いているページを開いた場合は既存タブへフォーカスを移す。
- 起動時は最後のウィンドウを復元する。閉じたタブとウィンドウの履歴（`Ctrl+Shift+T`）は永続化し、順に閉じた場合でも戻せる。
- 画面分割はアプリ内に持たず、タイル型 WM（niri）に委ねる。

実装メモ（2026-12-22、W-12。マージ 9fd1870・コミット a09ac70）:

- **状態の分離**: プロセス共有の `FolioCore`（`Rc`）が source・snapshot・summaries・status・titles・buffers・embed_revs・frecency・today/clock・interpreter_reruns・prefetch_pass・closed_tabs・全ウィンドウの tabs/active レジストリ・releasing を持つ。ウィンドウごとの `FolioState` は tabs/active、chooser/palette/calendar/info/delete/lightbox、home_sort、focus/last_editor_focus/pending_fragment、root/status_dot/add_button、エラー signal、pending_windows を持ち、`Rc<FolioCore>` を `Deref` して既存の参照を維持する。`FolioState::new_window_state(core)` が独立ウィンドウを作る。詳細は [text-buffer.md](text-buffer.md) §2・§8。
- **本文バッファとビュー**: `DocumentBuffer` は本文の `text` Signal・rev/dirty/save/conflict・links/outline/info・embed 解決キャッシュ・embed_views だけを持つ。本文エディタのハンドルは `BufferView { editor, host, cells }` として view_id（タブごと）で `views` に保持し、最初のビューを primary として既存の `buffer.host/editor/cells` に残す。2つ目以降のウィンドウは別ハンドルを使い、埋め込み出現のパスは `{owner}@{view_id}/...` になる。fold はタブ固有の Signal、埋め込みの折りたたみは widget ローカル。`redecorate_all` / `in_preedit` / `clear_history` は全ビューを走査する。
- **複数ウィンドウ**: `Shift`＋クリック（`LinkGesture::NewWindow`）は新しいウィンドウを開く。新ウィンドウは独立したタブ・履歴・モーダル・フォーカスを持ち、`DocumentBuffer` は共有する。未解決リンクは新ウィンドウで作成し、同名候補は chooser の gesture と heading fragment を維持する。`open_with_gesture_fragment` が Current と NewWindow の両方で `#fragment` を適用し、新ウィンドウでは `pending_fragment` に設定してレイアウト／エディタのマウント後に見出しへジャンプする（同名候補を選んだ後も適用する）。
- **閉じたタブ履歴**: `ClosedTab { id, title, kind, window_id }` を core 共有の `closed_tabs` に持ち、`SessionFile.closed_tabs` に上限50件で永続化する。`SessionWindow` は安定した `id: u64` を持ち、`SessionClosedTab` / `ClosedTab` の `window_id: Option<u64>` とともに永続化する。`Ctrl+Shift+T` は元のウィンドウがまだ開いていればそのウィンドウのタブとして復元してフォーカスし（別ウィンドウならそのウィンドウの tabs/active signal を更新）、元のウィンドウが存在しなければ同じ `window_id` で新しいウィンドウを作って復元する。古いキャッシュの `window_id` なしエントリは現在のウィンドウに戻す。
- **起動時復元**: `SessionFile` に `windows: Vec<SessionWindow>` を追加し、旧 `tabs`/`active` も後方互換で読む。最初のウィンドウは同期復元し、残りは layout 内で `open_window` して復元する。`closed_tabs` も復元する。snapshot モードは従来どおりセッションを無視する。最後のウィンドウを閉じるときは、そのウィンドウのタブを `SessionFile` のフォールバックとして保存する。旧シェルの保存は互換を取らず、旧 `tabs`/`active` だけを保存する（新シェルの `windows`/`closed_tabs` は上書きされる）。
- **ウィンドウの close**: `on_close_request` → `close_window`。ウィンドウは閉じる順序を問わず独立して閉じられ、最後のウィンドウを閉じるとアプリが終了する。非最後のウィンドウは自分のタブと到達可能な埋め込みだけを flush し、他ウィンドウの保存失敗で閉じられない。最後のウィンドウは全 buffer を flush する。閉じたウィンドウのタブは `closed_tabs` に記録し、その view のハンドルを破棄して core から登録解除し、到達不能なバッファを解放してセッションを保存する。任意のウィンドウを閉じられるよう `anti-webui-app` 0.1.0 を `third_party/anti-webui-app` に vendoring し、workspace の `[patch."https://github.com/bea4dev/AntiWebUI"]` で差し替えた。変更は runner のウィンドウ終了処理のみで、最初のウィンドウの終了で全ウィンドウを閉じる特別扱いを削除し、最後のウィンドウが閉じたときにスレッドを終える（`Command::Close` も通常のウィンドウとして閉じる）。
- **バッファの到達可能性と削除**: バッファを解放してよいかは `FolioCore` の全ウィンドウの tabs から判定する。ウィンドウ／タブを閉じると、その view_id のハンドルと `@{view_id}/` の埋め込みビューだけを破棄し、他ウィンドウが参照する `DocumentBuffer` は残す。削除は全ウィンドウのタブ・履歴・`closed_tabs`・view に波及し、`discard_view` は全 buffer の views/embed_views から `@{view_id}/` を除去する。`all_view_handles` は views に登録中のものだけを返し、`document_row` のタブ不在フォールバックは view を登録しない。旧シェルの保存は互換を取らず、旧 `tabs`/`active` だけを保存する。
- **残制限**: Undo/Redo の共有は未達（[text-buffer.md](text-buffer.md) §6）。W-4 購読は未着手、W-10/C-8 の未変換フェンス遷移は範囲外。詳細は [記録](../../records/2026-12-22-folio-desktop-w12.md)。

実装メモ（2026-12-23、モック寄せ。コミット 86cfa48・df9a5fe・71ae80c・e4f56b2）:

- 上端の予約を 42px に統一し、editor / home / links / calendar / palette / attachments の全画面で同じにした。タブは高さ 36px、タイトル 13px SemiBold、最小 100px・最大 180px。非アクティブの `×` はホバー時のみ（アクティブは常時）。戻る/進む/`+` は 36×36px で、`+` はタブ列の直後に置く。
- アイコンは **Lucide** に差し替えた（2026-12-24）。`apps/wiki-gui/assets/lucide.ttf`（lucide-static 1.96.0 の公式 TTF、ISC。`assets/lucide-LICENSE.txt` を同梱）を1つの共有フォント family `lucide-local` として登録し、`apps/wiki-gui/src/icons.rs` が使うグリフ（43個＋カレンダー復帰用 `LocateFixed`・ホーム用 `House` の計45個）のコードポイントを定義する。`icon(icons::...)` が `text(symbol.ch)` で描く方式は従来と同じで、SVG パスではない。`anti-webui-symbols-outlined` は wiki-gui の依存から外した。画面の記号はすべて `icon(icons::...)` で、テキスト文字/絵文字の記号は使わない（`#` の見出しマーカー、折りたたみの「 …」、区切りの「·」「—」は文字）。主な対応は 閉じる=`X`、追加=`Plus`、戻る/進む=`ArrowLeft/ArrowRight`、警告=`TriangleAlert`、チェック=`Check`、メニュー=`Ellipsis`、開く=`ExternalLink`、コピー=`Copy`、カレンダー=`Calendar`、カレンダー復帰=`LocateFixed`、検索=`Search`、設定=`Settings`、ホーム=`House`、並び替え=`ArrowUpDown`、削除=`Trash2`、画像=`Image`、再読み込み=`RefreshCw`、リンク解除=`Unlink`。モックの `typeScale.tab` も 13 に揃えた。
- 詳細と残制限は [記録](../../records/2026-12-23-folio-desktop-mock-audit.md)。

## 4. 画面骨格

常設のクロームを持たない。画面にあるのは本文・タブ・左下の日付オーバーレイだけである。

- 本文は**中央カラム（800px）**。表・コード・埋め込み・Interpreter は 800px カラム内に収める。左右へ広げるのは**幅広の画像だけ**とする（`!{{ }}` の合成ブロックは未実装でカラム幅）。
- **常設の目次を置かない**。長いページの移動は `Ctrl+K` の見出しジャンプ（D-54）で行う。
- **下部ステータスバーを置かない**。接続状態は右上の小さな点（異常時のみ赤）で示す。保存は自動（停止後 800ms のデバウンス）で、失敗だけ知らせる。
- タイトル下の更新日・作成日を常時表示しない。メタ情報とプロパティは `Ctrl+I` のポップアップで見る。
- 左下に**日付のオーバーレイ**を置く（全幅のバーにしない）。クリックでカレンダーを開き、デイリーノートへ移動する。

実装メモ（2026-12-22、2026-12-23 更新）:

- `Ctrl+I` は読み取り専用のモーダルで、上部にタイトルと閉じるボタン、本文に `user.*` のみを「プロパティ」として read-only の素の行で表示し（キーは等幅 `text-muted`、値は sans で箱・背景なし、未編集のため hover も付けない）、フッターはテキストのみの「更新 YYYY-MM-DD HH:MM」「作成 YYYY-MM-DD HH:MM」（アイコンなし）と右下に「ページを削除」を置く。語数・タグ・別名・種類の行は出さない（種類の内部値 `page` 等も画面に出さない）。`user.*` の編集・追加・削除は未実装。ポップアップは上端から 180px の位置に置く。
- ホームタブやアクティブページが無いときは開かない。表示はアクティブタブ（ホスト）の情報で、埋め込み内の編集から開いた場合もホストの情報・ホストへのフォーカス復帰になる。
- 表・コード・埋め込み・Interpreter のブレイクアウトは廃止し、本文 800px 内に収める。ブレイクアウトを維持するのは幅広画像だけで、intrinsic width が 800px を超えるとき `breakout = min(80, max(0, (幅-800)/2 - 24))` の範囲で左右へ広げ、狭い窓では縮小する。
- 本文タイポグラフィは上余白 56px（タイトル y≈100）、本文 15px・行高 1.75、見出し h1=24 / h2=19 / h3=16。タイトル入力欄は 30px を維持する。
- `Ctrl+I` は 520px の情報ポップアップで、フッター右のゴミ箱アイコン＋「ページを削除」から 420px の削除確認を開く。削除後はタブ・buffer・履歴・一覧を掃除し、隣タブへ移る（§9）。日時はサーバ `PageInfo.created_at` / `updated_at`（UTC マイクロ秒）をローカル時刻の `YYYY-MM-DD HH:MM` に統一し、0 の旧サーバでは旧 `created` / `updated` 文字列へフォールバックする。wiki-server の `Content` は `created_at`（新規作成・保存時に `now_micros()`、旧データは serde default 0）を保持し、`PageInfo` が両マイクロ秒を返す。

残制限（2026-12-23）:

- インスペクタの `user.*` は read-only で、編集・追加・削除は未実装。
- パレット/カレンダーのスクリムは全画面（モックは top 42px から）。モーダル中に背面の top bar を操作させないための例外。
- 未作成リンクは実線の下線（AntiWebUI の `LineLook` は bool underline のみで破線を持たない）。
- 埋め込みフォーカス時の `Ctrl+E` キーヒントは、キー処理を配線しないヒントは誤誘導になるため表示しない。
- 2-hop の子の行間で同じページが重複し得る（P2、未修正）。

## 5. 読み書きの体験

### 5.1 開いたら編集

ページは開いた時点で編集状態にある。読み面と編集ボタンを持たない（Android と同じ規則。[android-design.md](android-design.md) §10–§13 が共通規則の正本）。

- 編集単位は文書1本。見出し・箇条書き・表・コードフェンスは `wiki-core` の派生解析であり、ブロック単位で本文を分けない。
- カーソルのある行は記号を淡色で出し、他の行は記号を隠して描画する。IME 変換中は再解析も装飾の切り替えもしない。
- 表はセルを直接編集し、コードフェンスは言語ラベル・行番号・コピー（アイコン、常時表示）を持つ。
- 保存は自動（停止後 800ms のデバウンス）。失敗だけ知らせる。

実装メモ（2026-12-22）:

- IME preedit 中は `decorate_rows` が直前の Row 列キャッシュを返し、再解析・再装飾しない。preedit 終了後に再解析する。フォーカス中の Edit/Editor の preedit を共通判定し、表セル・タイトル・パレットの変換中もシェルショートカットと Escape の戻りを抑止する。
- preedit 中の外部更新・reload は `pending_workspace` に保留し、50ms の settle タイマーで終了を待って install する。最大約50ms遅延する。install 時は dirty／`save_generation` を確認し、保留中の編集があれば破棄して上書きしない。`on_buffer_change` で `pending_workspace` を無効化する。
- 外部更新・競合リロードのクリーン install は `EditorData::clear_history` を直接呼んで Undo 履歴をクリアする。`Ctrl+R` の `refresh_summaries` は rev が異なる clean・非 preedit・非 conflict の開きタブ本文を workspace から install する（dirty は保持し、rev 一致時は余分な RPC を呼ばない）。`flush_all` は全 buffers を対象にし、pin された dirty／競合も保存して失敗で close を prevent する（clean な conflicted は従来どおり閉じられる）。`save_active` / `close_tab` / `flush_all` は未確定の `title_draft` を commit してから flush する。
- 表は角丸 10px でクリップし、外枠 1px `hairline`、列（セル）間の縦罫線 1px `hairline` を引く。ヘッダ行のみ `surface-raised` の面＋SemiBold、本文行は面を持たない（背景色なし）。セルは 13px `text-muted`（フォーカス中は `text`）。解決済みリンクは `accent`・下線なし、未作成リンクは `missing` 色＋下線（AntiWebUI の `LineLook` は bool underline のみで破線を持たないため実線で代替）。本文タイポグラフィは §4 の実装メモのとおり。
- コードのハイライトは `fn` を `text-muted`、`hledger::parse` のようなモジュールパス付き呼び出しを `accent` にする。コードブロックのコピーアイコンは常時表示する。
- タスクのチェックボックスは本文との間隔を 10px にした。入れ子リストのインデントはレベルごとに固定 33px とし、プロポーショナル本文フォントでも揃える。インデントガイドの x は親マーカーの5pxドット中心に合わせる（`anchor = indent_bytes - 1` を2バイト=1レベルとして `depth = anchor / 2`、`x = depth * 33 + 9`）。実線・破線の両ガイドを同じ列に載せ、行高全体をカバーして隣接行で連続させる（旧「スペース幅×インデントバイト列」の方式は廃止）。
- 箇条書きガター・折りたたみ・タスクリスト・インデントガイドは、Android の規則を `crates/wiki-core/src/list_controls.rs` に移して Desktop と共有する（[記録](../../records/2026-12-22-folio-desktop-list-controls.md)）。非アクティブ行は箇条書きを 18px 枠内 5px ドット、タスクを 16px チェックボックス（完了は `accent` 面＋チェック＋本文取り消し線）で描き、カーソル行はソース記号を淡色のまま残す。チェックボックス／左ガターのシェブロンはクリックで編集・fold（1回の undo、キャレット保持）、`Ctrl+Enter` はキャレット行のタスク切替。隠れた行は高さ0に畳み、折りたたみ行末に控えめな「 …」を非編集ウィジェットで出す。`↑`/`↓` は隠れ行をスキップし、キャレットが隠れ行へ入ると展開する。ガイドは実線 2px・破線 3px on/6px off、本文行高 15px×1.75 から導出して隣接行で連続させる。fold 位置は編集でずれたとき `TextEdit(start/old_end/new_end)` で写像してから `retain_folds` する（折りたたみ行より上の編集に追従）。fold はタブごとの ViewState（`FolioTab` の Signal、Undo 対象外・永続化なし・タブ遷移でリセット）。Code/Table/Embed 内の行にはガター・ガイドを出さず、そのブロックを跨ぐ fold を拒否する。残制限: 折り返し行は最初の視覚行のみ、PageUp/PageDown は隠れ行をスキップしない、Code/Table/Embed を子に含む項目は fold 不可、埋め込み内エディタは fold なし、ガイド x は2バイト=1レベルの近似（タブ/スペース混在でずれ得る）、ヒットエリアはチェック 16px / シェブロン 18×22px、省略記号は非編集ウィジェット。

### 5.2 書式（auto-surround）

書式のツールバーを**持たない**。テキストを選択した状態で記号を入力すると、選択文字を上書きせず**記号で囲む**（`*` で強調、`` ` `` でインラインコード、`[` で `[[リンク]]`）。囲んだあとのカーソルは**閉じ記号の内側**に置く。キー操作（`Ctrl+B` など）も同じ結果にする。

### 5.3 埋め込み（`![[...]]` と `!` フェンス）

- 区切りは**上下のキャップ**（面の明度差で示し、枠線を使わない）。**下端は本文コンテナ自身の下端 1px の `hairline-strong` ボーダーに統合**し（角丸 10px に沿って閉じる）、ボタン用の行を足さない。ネストしても空帯が積み上がらない。
- 操作は**上キャップに集める**（折りたたみトグル・ページで開く・`⋯` メニュー）。折りたたむと**タイトル行の1行だけ**になり、右端に「開く」と `⋯` の両方を残す。
- ラベルは**snippet の形式・言語のみ**（`ledger` など）。ページの埋め込みにはラベルを出さない。
- 中身は参照先の `ContentId` に直接バインドし、ホストの本文を変えない（D-19）。
- **深さ**: 2まで編集可、3は読み取り専用（本文は展開するが、ほかの解決済み埋め込みと同じ折りたたみシェブロンを持つ）、**4以上は警告を出さず通常のリンクへフォールバック**する（埋め込み由来が分かる控えめなアイコンだけを添える）。
- 参照が解決できない場合は削除と断定せず、キャップなしの淡い1行に `unlink` アイコンと対象名だけを静かに示す（メニューは右端）。

実装メモ（2026-12-22）:

- 解決済み埋め込みの `⋯` は「ページで開く」「リンク解除」の2項目（「編集」は置かない）。その場編集は本文のクリック／フォーカスで始め、`Esc` でホストへ戻る。Interpreter のメニューは「参照をコピー」を維持したまま「リンク解除」を追加する。未解決の非 Interpreter 埋め込みの既存メニューにも「リンク解除」を追加する。
- 「リンク解除」は上キャップの `⋯` から行い、Android（[android-design.md](android-design.md) §10）と同じ単純解除にする（[記録](../../records/2026-12-22-folio-desktop-unlink.md)）。ページ埋め込みは行頭の空白を保ち最初の `!` だけを外して `[[...]]` に戻し（target/label/fragment 保持）、`!` フェンス・`!{{ }}` クエリ・Interpreter はその行（複数行フェンスはブロック全体）を改行ごと削除する。解除は編集欄の1回の undo 可能な編集で、ホスト本文は dirty になり自動保存に乗る。ネスト埋め込みは編集対象バッファを編集しホストは変えない。範囲が変わっていた／見つからない場合は何もしない。要件 §5.3 は単純解除に合わせて更新済みで、2択確認ダイアログ（本文を残して独立した Content にする／参照だけを外す）は将来の検討とする（独立 Content 作成・本文参照置換の意味論が未決のため）。
- コードブロック・表・埋め込み（キャップ/本文）・Interpreter・未解決埋め込みの角丸は 10px に統一する。埋め込み・Interpreter の下端の独立した 1px 閉じ線は廃止し、本文コンテナ自身の下端 1px `hairline-strong` ボーダーに統合した（角丸 10px に沿って閉じる。snippet は下端線なしを維持）。表は外枠 1px `hairline`、列間縦罫線 1px `hairline`、ヘッダ行のみ `surface-raised`、本文行は背景なし。
- snippet の埋め込みはキャップ高さ 30・`code-bg` の本文・タイトルなし・言語ラベル（`text-muted`、等幅 11px）・右にコピーと `⋯`（開くボタンなし）で、下端の閉じ線を出さない。本文は行番号付きで、プレビューは複数桁対応の右揃え、編集時は gutter を出す。
- 編集可能な埋め込み（表セルを含む子孫）にフォーカスすると、上キャップの背景を `accent-quiet` に変えるだけにする（全周の枠線・`Esc` キーチップ・完了チェックは出さない）。キャップの `⋯` メニューは「ページで開く」「リンク解除」の2項目。解決済み埋め込みは深さ3でも折りたたみシェブロンを出して畳め、折りたたみ時は上キャップの下角も `rounded(10px)` にして4隅を同じ角丸にする（展開時は上2隅のみで本文の下端ボーダーが角丸10pxに沿う）。折りたたみ切替は即時（アニメーションなし）。キャップ左の折りたたみシェブロンの背景は開閉状態で変えず、通常は透明・ホバー時のみ `surface-hover` の角丸6px（クリック直後のホバーも同じ規則）。
- 未解決の非 Interpreter 埋め込みは **Option C**（キャップなしの高さ36px・1行、`surface` 面・角丸8px、左12px/右8px）。左に `LINK_OFF` 14px `text-faint` と対象名（13px `text-muted`、空なら出さない）、右に28pxの `⋯` ボタン（14px `text-faint`）を置く。警告色・警告アイコン・開くアイコン・枠線・下端の閉じ線は出さない。メニューは「参照をコピー」と、解除可能なら「リンク解除」。
- 残制限: リンク解除は単純解除のみで、2択確認ダイアログ（本文を残して独立 Content にする／参照だけを外す）は無い。フラグメント付き埋め込み・深さ3はメニューを出さないため解除不可。深さ4以上のリンクフォールバックにもメニューなし。読み取り専用プレビュー内のネスト埋め込みは解除メニューなし。未解決 Interpreter・未接続／エラーは解除不可（再実行のみ）。フォーカス時の `Ctrl+E` キーヒントは、キー処理を配線しないヒントは誤誘導になるため表示しない。snippet プレビューのシンタックスハイライトは無い。入れ子のキャップ高さは 40px のまま。箇条書きガター/折りたたみ・タスクリスト・インデントガイドは実装済み（残制限は §5.1 の実装メモ）。
- モック間の不整合: `embed.elyx` の本文色は `surface`、`editor.elyx` と design は `code-bg` で、design の `code-bg` を正とした。

### 5.4 添付

- 画像は本文に**インライン**で置く（キャップや枠を付けない）。幅広のものは中央カラムから左右に広げてよい。
- クリックで**全画面拡大**（`Esc` で閉じる）。
- 挿入は **`Ctrl+V` の貼り付け**と**ドラッグ＆ドロップ**を主導線とする。
- **ファイル名は平常時は出さない**。画像にホバーしたときだけ、画像の内側（左下）に控えめにオーバーレイする。
- 原本が未到着のときは、高さ48pxの一行（`surface-raised`・角丸10px・左右12px）に、画像アイコンと等幅ファイル名、右に「同期待ち」と再読み込みのアイコンだけを静かに出す。

実装メモ（2026-12-22）:

- 解決先が `kind=attachment` の `![[id:<hex>]]` を、キャップ・閉じ線なしのインライン画像として描く（`ImageSource::Bytes`、基本はカラム幅、幅広のみブレイクアウト、`aspect_ratio` は属性 `width` / `height` から）。クリックで全画面ライトボックス（スクリム `SCRIM_LIGHTBOX`（alpha ≈0.99、背面の画像が透けない濃さ）・画像・ファイル名・閉じる。閉じるボタンは右上から `right:24 / top:40` に置き接続ステータスドットと離す。Esc／スクリム／閉じるボタンのみで閉じ、画像・ファイル名クリックでは閉じない。閉じるとフォーカス復帰）。平常時はファイル名を出さず、ホバー時のみ画像内側左下に出す。原本未到着は Option B の48px一行（`surface-raised`、画像アイコン15px `text-muted`・等幅ファイル名13px `text-muted`、右に「同期待ち」12px `text-faint`・再読み込み28px/15px `text-muted`）を出し、再試行できる。
- 原本が到着して pending 行が画像へ差し替わるときのレイアウトシフト対策として、`BufferView` の文書スクロール `NodeRef` を `EditorOptions.scroll` で埋め込みまで渡す。pending 行を表示していた occurrence path を `FolioState.pending_attachments` に記録し、その path の解決画像が初めてレイアウトされたとき、画像コンテナの `on_resized` で高さ増分 `new_height - 48px` を求める。画像上端がビューポート上端より上（`offset_in(scroll).y < scroll_offset().y`）なら `scroll_to(y + delta)` を一度だけ行い、画像より下の内容の見た目位置を保つ。画像上端が画面内にある・スクロールしないページでは何もしない。
- ファイルのドラッグ＆ドロップで `attachment_put` し、ドロップ位置に `![[id:<hex>]]` を1回の undo 可能な編集で挿入する（行中なら前後に改行を補ってブロック化）。10 MiB 超は metadata で先に判定し、失敗はトップバーに短いエラーを出す。添付は編集バッファ化しない。
- 幅広画像は intrinsic width が 800px を超えるとき最大 80px/側までブレイクアウトし、狭い窓では縮小する。
- 添付キャッシュは `(ContentId, hash)` キーで LRU 上限8件にし、`resolve_embed` で bytes の SHA-256 と `attachment.binding` を検証する。
- 残制限: `Ctrl+V` の画像貼り付けは AntiWebUI に画像 clipboard API が無く不可。生 `image/*` MIME のドロップは未配線（`text/uri-list` のファイルパスのみ）。SVG の `width` / `height` なし。node backend の添付未対応。GUI の添付キャッシュはメモリのみ。カードのサムネイルは、サーバの `Summary.thumbnail`（ページが最初に埋め込む attachment の Content ID）があるとき**画像プレースホルダのスロット**を出すだけで、実画像は表示しない（画像パイプライン未実装）。ドロップ中オーバーレイ「離すと挿入」は AntiWebUI に外部ドラッグ中の状態通知が無いため未実装。ライトボックスの Esc キーチップなし。スクリム濃度はモックと差がある（ライトボックスは `SCRIM_LIGHTBOX` でほぼ不透明）。カードのフェードは `home.elyx` と `links.elyx` で値が異なるため `links` 側に統一し、2026-12-23 の実UIフィードバックで高さ26px・オーバーフロー時のみ・コンテンツ領域の下端基準に統一した（モック未追随）。

### 5.5 Interpreter（`![provider(...)]`）

- 埋め込みと同系統の**静かな枠**にする。上にプロバイダ名と種別、本体に結果、操作は**再実行とメニューのアイコンのみ**。下端は本文コンテナの下端 1px の `hairline-strong` ボーダー（角丸 10px に沿う）。
- エラーと未接続も**強調色を使わず静かに1行**で示し、再実行のアイコンだけを置く。

実装メモ（2026-12-22）:

- 上キャップは登録名を最後の `/` で provider 名と種別に分け（スラッシュなしは名前のみ）、`partial` なら小さく「一部」を添える。折りたたみは持たない。本体は `display` を角丸 10px の面に出し、下端は本文コンテナ下端の 1px `hairline-strong` ボーダー、`text/markdown` もリッチ描画せずプレーンテキストにする。
- エラーは日本語見出し「実行できませんでした」に code と message を控えめに添え、未接続は「未接続」。どちらも再実行だけを置き、詳細は stderr に出す。
- 深さ4以上はクリック不可のプレーンテキスト（`LINK_OFF` アイコンと `provider(args)`）。未解決の間は provider 分割表示と「参照不可」の専用プレースホルダを出す。
- 埋め込み出現のキャッシュキーは `block.start` ではなく `ordinal:embed_cache_key` を使い、無効な `EmbedView` を剪定する。埋め込み先の一時読込失敗は rev=None でキャッシュし、status 復帰／refresh で再試行する。`refresh_buffer_meta` の失敗時は status を同期する。`prefetch_one` の clone は借用にした（summaries Vec の clone は残る）。
- ローカル `provider_call` は `wiki/backlinks`・`wiki/outline`・`wiki/transclude` のみ。args は生のまま送り `depth: N` だけを解釈する。timeout・capacity・loading 表示・stale キャッシュ・取得時刻表示・ストリーミングは未対応（[記録](../../records/2026-12-22-folio-desktop-interpreter.md)）。

### 5.6 競合

- 保存・タイトル更新の 409 `revision_conflict` を検出し、その Content の自動保存を止める。下書きと dirty は残し、接続状態は失敗にしない。競合中は終了時保存などの背景経路も書かず、明示の上書きと `Ctrl+S` だけがサーバの現在の revision に書く。
- 本文の上に危険色を使わない短い通知を出し、競合した項目（本文・タイトル・タグ・別名）と2操作を置く。「読み直す」はサーバの写しで下書きを置き換える（競合時点より新しい版のときだけ）。「この端末の下書きで上書き」はサーバの現在の revision に対してこの端末の下書きを明示的に書く。
- フィールド単位のマージや解決 UI は持たない。正となる解決はノードアプリの競合画面で行う（D-42・C-11）。Linux にはノードアプリの入口が無いため、Folio Desktop から競合画面へ誘導する導線は未実装。

## 6. ホーム（`Ctrl+T` の一時タブ）

固定のホームタブを置かない。`Ctrl+T` で一時的に開き、ページを開くとそのタブごと上書きされる。

- **6列の正方形寄りカードグリッドを中央寄せ**にする（220×176、列間16px・行間16px、部分行は左揃え）。幅が狭いときは列数が減る。ヘッダもグリッドの左端に揃える。日付オーバーレイを避けるため領域の下に 120px のボトムスペースを置く。
- カードの規則: **タイトルを最上部**に置き、SemiBold ＋ `colors.text`。コンテンツ領域は4辺 18px の padding に統一する。本文の抜粋は 11.5px で残り高さを flex で満たし、**実際にオーバーフローしたときだけ**下端に高さ 26px のフェードを出す（カード面の色、ホバー時は hover 面。フェードはコンテンツ領域の下端＝カード下端-18px に接し、上端 35% は透明）。短い抜粋ではフェードを出さない。画像を持つページは**タイトル → 全幅の画像帯 → 抜粋**の順で出し、画像帯は基本 88px（カード幅いっぱい、左右の padding を負マージンで打ち消す）だが、抜粋が収まらないときは不足分だけ縮めて抜粋領域を確保する（最小 48px、それでも溢れる分はフェード）。抜粋のハードカット（旧80文字）＋末尾「…」は廃止し、フェードに一本化する（サーバ `model::excerpt()` と GUI `excerpt_of` は切り詰めない。パレットの検索結果行のみ一覧性のため表示側で72文字に切り詰めて「…」を付ける）。現状は画像プレースホルダのスロットで、実画像は出さない。空ページはタイトルのみ。長いタイトルは2行まで。
- 並び替えは `surface` のセグメント枠（高さ36、padding 2、gap 2）に 38×32px のアイコンボタンを3つ並べる（更新順・リンクが多い順・孤立ページ）。ラベルは出さず、選択中のものだけ面で示す。リンクが多い順は `LINK` アイコン。
- 右上に定期ノートへの入口（時計 `SCHEDULE`）・新規作成・`Ctrl+K` の 36×36px アイコンを間隔 8px で置く。件数は出さない。

## 7. コマンドパレット（`Ctrl+K`）

- 幅 680px の中央パネル。**1本のリスト**にし、「ページ」「本文」のようなセクション分けをしない。
- **タイトルは常に SemiBold ＋ `colors.text`**、抜粋は一段落とした `colors.text-muted`。一致箇所だけ `colors.accent` にする（一致の位置でタイトルの明暗が反転しない）。
- 空入力のときは **Frecency 順**（頻度×直近、現在のページに依存しない）。末尾に**日付タイトルのデイリー行**（例 `2026-12-21`）と `Ctrl+D` を置く。
- 作成の行（`『X』を作る`、`Ctrl+Enter`）は、**入力語と完全一致するページが無いときだけ**出す。
- **設定は常時表示しない**。「設定」と検索したときだけコマンドとして現れる。
- **ホームも常時表示しない**。空入力では出さず、`ホーム` または `home`（大小文字区別なし）と検索したときだけ、`Ctrl+T` のショートカットヒント付きコマンド行として現れる。選ぶと一時ホーム（カードグリッド一覧）を開く。設定と同じく、同じ語の完全一致ページがあってもコマンド行を出し、作成行は抑制する。
- 見出しジャンプ: `#` を入力する（または `Ctrl+Shift+O`）と現在のページの見出しが候補に出て、選ぶとその見出しへ移動する。**常設の目次を置かない代わり**の移動手段である。
- 検索結果の専用画面は作らない。このパネル内で完結させる。

実装メモ（2026-12-22）:

- 空入力の Frecency は上位20件までに制限する。今日のページがその一覧に含まれるときは、重複を避けるため末尾のデイリー行を出さない（[記録](../../records/2026-12-22-folio-desktop-home-links-palette.md)）。
- デイリー行と `Ctrl+D` が作るページは、Desktop のローカルサーバの `create_page` が属性を取れないため、ISO 日付タイトルと `# YYYY-MM-DD\n\n` の本文だけの暫定。`wiki.period` / `wiki.date` / `wiki.template` とテンプレート生成は未実装で、既存デイリーも ISO タイトル一致で探す（[daily-note.md](daily-note.md) §8 Must / FR-56 との乖離）。
- 「設定」コマンドは、タイトル「設定」のページを開く／作る暫定（Desktop に設定画面が無いため）。
- 「ホーム」コマンドは `Ctrl+T` と同じ一時ホームを開く。検索語が `ホーム` / `home` のときだけコマンド行（アイコン `HOUSE`、ヒント `Ctrl+T`）を出し、検索結果・作成行は設定と同じ規則で扱う。パレット内で `Ctrl+T` を押してもホームを開く。
- 検索入力欄（高さ56px）と候補リストの間に 1px `hairline-strong` の区切り線を引く。選択行は枠線を付けず面の明度差だけで示す（選択=`surface-hover`、非選択は透明、非選択 hover も `surface-hover`）。
- 見出しジャンプ時は入力欄左のアイコンを `#`（等幅 `accent`）にし、候補行の先頭に等幅10px `text-faint` の `H1` / `H2` … のレベル手がかりを添える。入れ子見出しのインデントは 28px。

## 8. 本文下のリンク・2-hop 領域

リンク・バックリンク・2-hop の居場所は**本文の直下に一本化**する。右のインスペクタや下部シェルフには分けない。

- ホームと同じ**6列のカードグリッドを中央寄せ**にする。カードは `Summary.thumbnail` があれば画像プレースホルダのスロットを出す（実画像は未実装）。
- **直リンクとバックリンクを区別せずフラットに並べる**（矢印も見出しも付けない）。相互リンクは1枚のカードに統合する。
- **2-hop は経由元ごとに1行**とし、**1列目をタイトル専用のアンカーカード**にする。アンカーは抜粋も画像も出さず、タイトルをカード内の中央に置き、`colors.accent-quiet` の面と左端 3px の `colors.accent` ボーダー（カード自身の左ボーダー。角丸 12px でクリップ）で通常カードと区別する。アンカー自体もクリックで経由元へ移動できる（通常=現在タブ、Ctrl/Cmd=裏タブ、Shift=新ウィンドウ）。
- 子が6枚以上ある場合は**2行目以降へ折り返し、1列目は空ける**。
- **重複を排除する**: 経由元として出したページは上段に出さず、上段に出したページは子に出さない。
- **同一グループ内のカード間は縦横とも 16px**、由来の境界（直リンク・バックリンク群と 2-hop 群の間、経由元 via が異なる 2-hop 群同士の間）には **32px のグループ余白**を置く。見出しも不自然な空白も入れない。領域の下に 120px のボトムスペースを置く。
- 本文の最終行とこの領域のあいだに**クッション**（無地の余白）を置き、その直前に 1px の区切り線を引く。執筆中の視界を妨げない。

## 9. ダイアログ

- **同名リンクの選択**: 候補行は**ページ名を繰り返さず**、本文の先頭で見分ける。行のクリック／`Enter` でそのまま開く（ラジオ＋確定ボタンの2段にしない）。「今後もこのページを開く」はチェックボックス1つに逃がす。並び順は**作成が古い順**（同時刻は Content ID 昇順）で、メタ情報を出さないぶん**この順序が唯一の手がかり**になる。
- **削除の確認**: 警告アイコンは1つ。コピーは「アプリ内では復元できません」のように、削除が管理ツールへ遷移すると誤読されない文にする。対象ページ名は入力欄に見える面に入れず、素のタイトルとして出す。

実装メモ（2026-12-22）:

- チェックボックスの文言は「今後もこのページを開く」で実装した（モックアップは「常に」）。チェック付きで開くと、クリックした本文リンクを `[[id:<hex>|<label>]]` に正規化し、見出しフラグメントは `id:<hex>#fragment` に保持、ラベルは元の表示名を維持、空ラベル `[[Dup|]]` も対応する。1回の undo で戻り、自動保存に乗る。範囲がずれている・char 境界外・既に `id:`・コード／埋め込みブロック内では何もしない。コード／埋め込み内のリンクはクリックしても chooser を開かず、パネル余白クリックで閉じない。
- 同名リンク選択は `dialogs.elyx` に寄せた 560px・padding 20・gap 16 のダイアログで、ヘッダ「同名のページがあります」と閉じるボタン、ページ名 19px SemiBold、候補カード radius 8 / padding 12。選択行は枠線を付けず `surface-hover` の面だけで示し、非選択も `surface` 面にしてパネル `elevated` と同化させない（非選択 hover は `surface-raised`）。本文は3行プレビュー（snippet/code は等幅 12px、ページ散文は IBM Plex Sans JP 12px、空ページは「（空のページ）」）。
- モック間の不整合: チェックボックス文言はモックの「常に」ではなく design の「今後もこのページを開く」を正とした。
- 通常クリックで候補を開くとタブ置換により元ページの buffer が release されるため、直後に戻っても正規化の undo 履歴は残らない（背景タブで開いた場合は undo 可）。
- 削除の確認は `Ctrl+I` の情報ポップアップ下部のゴミ箱アイコン＋「ページを削除」から開く 420px のモーダル。警告アイコン1つ、「ページを削除」、対象タイトルは素のテキスト、「アプリ内では復元できません」、キャンセル／削除、×。キャンセルは枠線を付けず `surface` 面（hover `surface-hover`）の柔らかい表現にする。Esc・スクリムで閉じてフォーカスを戻し、背面のキーを遮断する。成功時はタブ削除・隣タブへ切替・履歴と一覧の掃除・他タブの再装飾を行う。409 は `current_rev` または workspace から rev を再取得して再試行でき、失敗はダイアログ内に短い文言を出す。
- 削除の入口は `Ctrl+I` のアクティブページのみ。最後の1タブを削除すると空のセッションを保存するが、次回起動は先頭ページを開く。

## 10. 視覚言語

### 10.1 配色（OKLCH）

設計の正本は `oklch(L% C H)` とし、Elyx ではそのまま解釈される。純黒・純白は使わない。無彩色にも極わずかな色味を載せ、色相 H を統一して調和させる（既定 H=282 の紫寄り。比較用に `hue=slate`（H=258）も登録してある）。**階層は枠線ではなく L の段差で作る。**

| トークン | oklch | sRGB | 用途 |
|---|---|---|---|
| `canvas` | `oklch(13.5% 0.006 282)` | `#08080A` | ボードの背景 |
| `bg` | `oklch(15.5% 0.007 282)` | `#0C0C0F` | ウィンドウ背景・本文面 |
| `code-bg` | `oklch(19.5% 0.009 282)` | `#141419` | コード・埋め込みの本体 |
| `surface` | `oklch(21.5% 0.011 282)` | `#18191F` | カード・表 |
| `surface-raised` | `oklch(24.5% 0.014 282)` | `#1F2027` | チップ・アイコンボタン・ヘッダー |
| `elevated` | `oklch(24.5% 0.014 282)` | `#1F2027` | パレット・ダイアログ・ポップオーバー |
| `surface-hover` | `oklch(28.5% 0.020 282)` | `#282934` | ホバー・選択行 |
| `selection` | `oklch(34% 0.040 282)` | `#34354C` | テキスト選択の面 |
| `hairline` | `oklch(27% 0.010 282)` | `#25262B` | 区切り線 |
| `hairline-strong` | `oklch(32% 0.013 282)` | `#323239` | インデントガイド・閉じ線 |
| `text` | `oklch(90% 0.006 282)` | `#DDDDE2` | タイトル・本文 |
| `text-muted` | `oklch(70% 0.010 282)` | `#9D9EA5` | 抜粋・補足 |
| `text-faint` | `oklch(55% 0.009 282)` | `#707177` | 構文記号・控えめなアイコン |
| `accent` | `oklch(74% 0.075 282)` | `#A3A6DA` | リンク・チェック・一致・フォーカス |
| `accent-quiet` | `oklch(24.5% 0.030 282)` | `#1E1F2F` | アクセントの薄い面 |
| `missing` | `oklch(63% 0.015 282)` | `#878892` | 未作成リンク |
| `danger` | `oklch(70% 0.105 20)` | `#D88383` | 削除・異常時のみ |
| `syntax-key` | `oklch(78% 0.090 300)` | `#C0ABE9` | コード |
| `syntax-string` | `oklch(80% 0.090 150)` | `#94CF9F` | コード |
| `syntax-number` | `oklch(82% 0.090 75)` | `#E7BC81` | コード |
| `syntax-comment` | `oklch(55% 0.020 282)` | `#6F707D` | コード |

コントラスト比（`bg` 上）: `text` 14.5、`text-muted` 7.3、`accent` 8.4、`danger` 7.0、`missing` 5.6、`text-faint` 4.0。本文と主要 UI は AA 4.5:1 以上。`text-faint` は構文記号と控えめなアイコン用で、本文には使わない。

### 10.2 フォント

- 本文・UI: **IBM Plex Sans JP**。スタイルは実在する名前だけを使う（Thin / ExtraLight / Light / Regular / Text / Medium / SemiBold / Bold）。SemiBold は `IBMPlexSansJP-SemiBold.otf` を同梱し、`WIKI_SANS_SEMIBOLD_FONT` として `flake.nix`・`build.rs`・`main.rs` で登録する（合成ではなく実ウェイト）。
- コード・等幅: **Monaspace Argon**。日付や数値は等幅にしない。

### 10.3 階層の作り方

- 主役（タイトル・見出し）は `colors.text` ＋ SemiBold。補足（抜粋）は `colors.text-muted` で一段小さく。三次情報は `colors.text-faint`。
- **枠線で囲わない**。面の明度差（`bg` → `surface` → `surface-raised`）と余白で分ける。境界が要る場所だけ `hairline` を 1px。
- 余白のリズム: セクション間は広く（24〜32px）、要素内は狭く（6〜10px）。
- 件数・バッジ・内部用語を画面に出さない。操作はアイコンにし、**ヒットエリアは 28px 以上**（見た目は 14〜17px）。

実装メモ（2026-12-22）:

- 同梱フォントの実ロード確認（2026-12-24）: `WIKI_SANS_FONT` は IBM Plex Sans JP Regular（4,234,536B, weight 400）、`WIKI_SANS_SEMIBOLD_FONT` は SemiBold（4,378,004B, weight 600）で、どちらも family "IBM Plex Sans JP" に2フェイスとして登録される。`shape_glyphs` で NORMAL は Regular、SEMIBOLD は SemiBold の blob に解決し、日本語・英数字とも同一 blob でフォールバックなし、合成 bold もない。`WIKI_MONO_FONT` は Monaspace Argon Regular（354,716B, 1フェイス）で `mono()` は "Monaspace Argon" を返し、コード・等幅の shape は同 blob。Bold(700) は同梱しない（現状 BOLD 指定なし）。`display()` の Noto Serif CJK JP は旧シェル専用で Folio では未使用（システム依存）。`build.rs` の同梱は `WIKI_*` が設定されたビルドのみで、未設定では空になる。
- 新シェルのコードブロックは `highlight::line` と `SYNTAX_*` トークン（`syntax-key` / `syntax-string` / `syntax-number` / `syntax-comment`）で着色する。対応言語（ledger/rust/json）のみで、それ以外はプレーン表示。
- スクリムは `folio_theme` の定数 `SCRIM` / `SCRIM_SOFT` / `SCRIM_FAINT` / `SCRIM_POPOVER` / `SCRIM_LIGHTBOX` に統一した。モーダルごとに使い分ける。パレット/カレンダーのスクリムは全画面のまま（モックは top 42px から）で、背面の top bar を操作させないための例外。
- 半透明・選択面の色は定数を使い、モックとの差は記録に残す。SemiBold は上記の同梱フォントで描画する。

モック間の不整合の正本判断（2026-12-22）:

- 埋め込み本文色: `embed.elyx` は `surface`、`editor.elyx` と design は `code-bg`。design の `code-bg` を正とした。
- カードのフェード: `home.elyx` と `links.elyx` で値が異なるため `links` 側に統一した。2026-12-23 の実UIフィードバックで、全カード共通に高さ 26px・実際のオーバーフロー時のみ・コンテンツ領域の下端（カード下端-18px）に接する方式へ統一し、モックは未追随。
- 日付オーバーレイ色: `editor.elyx` は `surface` 系、`calendar.elyx` は `surface-raised` 系。閉じている間 `surface` / `text-faint` / `text-muted`、カレンダーを開いている間 `surface-raised` / `accent` / `text` と開閉で切り替える。
- 同名リンクのチェック文言: モックは「常に」、design は「今後もこのページを開く」。design を正とした。
- パレット/カレンダーのスクリムは、モーダル中に背面の top bar を操作させない安全上の理由で全画面のまま（モックは top 42px から）。スクリム濃度もモックと差がある。
- `shell-a.elyx` は D-51 で不採用の比較案であり、実装が一致しないのは正しい。

## 11. 実装の順序

1. 環境: `flake.nix` の `LD_LIBRARY_PATH` に wayland を足す。
2. 実証: `text_editor` の `LineLook` で wiki 記法の decorate と表のセル編集を動かす（W-9・W-11 の前提）。
3. 土台: `WikiSource` の境界を切ってデータ層を移し、シェルとタブを新しい骨格で作る。
4. 編集面: 単一ページの Live Preview と自動保存 → 表・コード → 埋め込み → 競合の取り込み。
5. 周辺: ホーム・`Ctrl+K`・リンク領域・添付・Interpreter・ダイアログ。
6. ギャップ: W-4（Subscribe）・W-5（添付）・W-10（1回保存）。

作業項目の ID と完了条件は [roadmap.md](../../roadmap.md) を正とする。
実装状況は [status.md](status.md) §3 を参照する。

## 12. モック

画面の正本は Elyx のファイルである。プロジェクトのルートはリポジトリ直下（`elyx.json`）。

```sh
elyx diagnostics                       # 全ファイルの検査
elyx render mockups/folio-desktop/screens/editor.elyx --ref editor -o /tmp/editor.png
elyx render mockups/folio-desktop/screens/editor.elyx --context hue=slate -o /tmp/editor-slate.png
```

| ファイル | 内容 |
|---|---|
| `tokens/colors.elyx` / `tokens/colors-slate.elyx` | 配色（既定 H=282 と比較用 H=258） |
| `tokens/type.elyx` | 文字サイズ |
| `screens/editor.elyx` | 本文の編集面と、上端の帯の出し分け |
| `screens/home.elyx` | `Ctrl+T` の一時ホーム |
| `screens/palette.elyx` | `Ctrl+K`（検索・空入力・完全一致あり／なし・設定・見出しジャンプ） |
| `screens/calendar.elyx` | 日付オーバーレイのカレンダー |
| `screens/links.elyx` | 本文下のリンク・2-hop 領域 |
| `screens/embed.elyx` | 埋め込みの各状態（通常・メニュー・折りたたみ・フォーカス・深さ2〜4・snippet・参照不可） |
| `screens/attachments.elyx` | 添付（インライン・ブレイクアウト・拡大・ドロップ・未到着） |
| `screens/interpreter.elyx` | Interpreter の結果・エラー・未接続 |
| `screens/inspector.elyx` | `Ctrl+I` のポップアップ |
| `screens/dialogs.elyx` | 同名リンクの選択・削除の確認 |
| `screens/selection.elyx` | auto-surround の before/after |
| `assets/icons/*.svg` | アイコン（`asset` の `fill` で着色する） |

### 2026-12-23 実UIフィードバックによるモック未追随差分

2026-12-23 の実UIスクリーンショット評価で、モック（`mockups/folio-desktop`）より今回のフィードバックを優先した仕様変更を入れた（コミット eceacb3）。モックは未更新で、次回モック更新時に追随が必要。

- 表: 角丸 10px・外枠 1px `hairline`・列間縦罫線 1px `hairline`、ヘッダ行のみ `surface-raised`、本文行は背景なし（旧: ヘッダのみ面で本文に縦罫なし、角丸 6px）。
- カード: 全カードを4辺 18px padding のコンテンツ領域に統一し、抜粋を flex で満たしてオーバーフロー時のみ下端 26px フェード。80文字ハードカット＋「…」を廃止（パレット検索行のみ表示側で72文字 truncate）。画像帯は基本 88px（全幅）、不足時のみ最小 48px まで縮む。
- カード間: 同一グループ内は縦横 16px（旧行間 12px）、由来の境界は 32px。ホーム/リンクの下に 120px のボトムスペース（日付オーバーレイ回避）。
- ブロック: コード・表・埋め込み・Interpreter・未解決埋め込みの角丸を 10px に統一し、埋め込み/Interpreter の下端の独立した閉じ線を本文コンテナ下端の 1px `hairline-strong` ボーダーに統合（snippet は下端線なし）。
- インデントガイド: x を親マーカーの5pxドット中心に合わせる（2バイト=1レベル、`x = depth * 33 + 9`）。実線・破線とも同じ列。
- 2-hop アンカー: 左アクセントを子 div からカード自身の左 3px ボーダーに変え、角丸 12px でクリップ。

### 2026-12-24 実UIフィードバック第2弾による変更・確認

2026-12-24 の実UIフィードバックを受けた変更と実装確認。モックは未追随で、次回モック更新時に反映が必要。

- 埋め込み: 折りたたみ時は上キャップの下2隅も角丸10pxにして4隅を揃える。フォーカス時はキャップ背景を `accent-quiet` にするだけ（全周枠・`Esc` チップ・完了チェックを廃止）。深さ3も折りたたみシェブロンを出し、折りたためる。`⋯` メニューは解決済み埋め込みで「ページで開く」「リンク解除」の2項目に統一（「編集」項目を廃止）。折りたたみは即時切替（アニメーションなし）。
- タブバー: 左上の戻る/進むアイコンのコントラストを上げる（有効=`text`、無効=`text-muted`）。
- パレット: 入力欄と候補の間に1px `hairline-strong` の区切り。選択行は枠線なしで `surface-hover` の面のみ。見出しジャンプの入力左アイコンを `#` にし、候補行に `H1`/`H2`… のレベル表示と 28px の入れ子インデントを添える。
- カレンダー: ヘッダを `‹` / 月ラベル（最小112px・中央寄せ）/ `›` のバランスにし、右上の復帰ボタンは時計アイコンではなくテキスト「今日」。今日のセルは数字の行高を 1.0・ドットとの間隔 3px にして下端の詰まりを解消。週数はその月に必要な 5/6 行だけを描き、パネル高も 316px/362px に伸縮する。5週の月に6行目を出さない。
- ダイアログ/ライトボックス: 同名リンク選択は選択行の `accent` 枠を外して面の明度差（`surface-hover`、非選択は `surface`、hover は `surface-raised`）に。削除確認のキャンセルは枠線をやめ `surface` 面に。ライトボックスの閉じるボタンを `right:24 / top:40` へ移し、スクリムを `SCRIM_LIGHTBOX`（alpha ≈0.99）にして背面画像の透けを抑える。
- インスペクタ: 更新/作成はアイコンをやめテキストのみ。`user.*` は read-only の素の行（箱なし）。日時は `PageInfo.created_at`/`updated_at`（UTCマイクロ秒）をローカル `YYYY-MM-DD HH:MM` に統一し、旧データは日付/ラベル文字列へフォールバック。wiki-server `Content.created_at` を追加し、`PageInfo` に両 timestamp を追加。
- 確認: フォントは IBM Plex Sans JP Regular/SemiBold と Monaspace Argon Regular が同梱実ファイルから解決し、フォールバック・合成 bold なし。raw ソースペインは `--line-look-proof` の撮影用ハーネスのみで本番シェルには出ない。埋め込みの折りたたみにアニメーションは無い。長文カードのフェードは既存のオーバーフロー時のみ・下端26pxで自然に収まることを確認。C の叩き台は `drafts/` に置いた（未解決の non-Interpreter は Option C、pending 添付は Option B を採用。ネスト埋め込みは字下げなし・背景なしで左 `[` ブラケットだけを示す Variant 1 改を `drafts/nested-embed-variant1-revised.elyx`、カレンダーの今日/選択/ドット分離3案を `drafts/calendar-today-indicators.elyx` に置き、未実装の叩き台として残す）。

### 2026-12-24 実UIフィードバック第3弾（Lucide移行・カレンダー復帰・pending/未解決の確定）

2026-12-24 の依頼による変更。正本モックの `attachments.elyx`（attachmentPending）と `embed.elyx`（stateUnavailable）は更新済み。旧ドラフト `pending-unresolved-drafts.elyx` と旧ネスト A/B ドラフトは整理した。

- アイコン: Material Symbols Outlined から **Lucide** へ全面移行。`lucide.ttf` を同梱し、`icon()` の描画方式（`text(symbol.ch)`、専用フォント family、SVG なし）は維持。現在45グリフを `apps/wiki-gui/src/icons.rs` に集約。ライセンスは ISC（`assets/lucide-LICENSE.txt`）。wiki-gui の `anti-webui-symbols-outlined` 依存を削除。将来アイコン追加時も同じ TTF のコードポイントを `icons.rs` に足す。
- カレンダーの「今日に戻る」: テキスト「今日」を廃止し、`LocateFixed` アイコンの28pxボタンに戻す。**今月表示中は非表示**にし、前月/翌月へ移動したときだけ右上に出す。押すと今月へ戻り再び非表示になる。ヘッダの `‹ 月 ›` バランスと週数可変（5/6行、316/362px）は維持。
- カレンダーの日付ドット: 非選択・非今日の日では「タイトルが ISO 日付（`YYYY-MM-DD`）と一致するページが存在する日」だけ `text-faint` の淡いドットを出す。今日または選択日は、デイリーページの有無にかかわらず `accent` のドットを出し（選択日は `accent-quiet` 背景・`accent` 数字・SemiBold も付く）、今日/選択の目印を兼ねる。月移動（前月/翌月）は対象月1日を選択にし、開き直しは今日へ戻す。
- pending 添付: **Option B**（高さ48pxの一行、上記§5.4）。旧120pxの空箱は廃止。正本モック `attachments.elyx` も更新。
- 未解決/参照不可の非 Interpreter 埋め込み: **Option C**（キャップなし36pxの1行、`LINK_OFF`＋対象名＋`⋯`、警告色/開くアイコンなし、上記§5.3）。`embed.elyx` も更新。Interpreter の未解決プレースホルダ（「参照不可」）は対象外で従来どおり。
- pending→画像差し替え時のスクロールアンカー補正（上記§5.4）を実装し、画像上端がビューポート上端より上なら高さ増分をスクロールに加える。画像が画面内なら何もしない。
- 折りたたみシェブロンの背景は開閉状態で変えず、通常透明・ホバー時のみ `surface-hover`。旧撮影で折りたたみ直後にホバー背景が見えたのは、クリック直後のポインタがボタン上にあったため（撮影ではポインタを外して再確認した）。
- ネスト埋め込みは当初 C/D を叩き台にしたが、その後 Variant 1 改（字下げなし・背景なし・左 `[` ブラケット）へ更新した（`mockups/folio-desktop/drafts/nested-embed-variant1-revised.elyx`、未実装）。

## 13. 参照

- 要件: [requirements.md](requirements.md) §8・§9
- 本文バッファ: [text-buffer.md](text-buffer.md)
- 合成編集の現状整理: [composition.md](composition.md)
- Android の共通規則: [android-design.md](android-design.md) §10–§13
- 実装状況: [status.md](status.md)
- 計画と決定: [roadmap.md](../../roadmap.md)
