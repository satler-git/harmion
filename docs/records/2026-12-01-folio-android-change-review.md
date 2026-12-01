# Folio Android 現行変更レビュー（2026-12-01）

状態: 記録
対象: 未コミットの変更のうち Folio Android とその依存（`android/folio`、`android/sdk`、`crates/folio-ffi`、`crates/wiki-core`、関連文書）
確認時点: 2026-12-01 21:56 JST。`git diff` の sha256 は `e3679a89…`。確認中も `docs/records/implementation-review.md` は更新されていたため、行番号はこの時点のものとして読む。
正となる実装: [android/folio](../../android/folio)、[crates/folio-ffi](../../crates/folio-ffi)、[crates/wiki-core](../../crates/wiki-core)

## 1. 方法と検証

- 未コミット差分を `android/folio`、`android/sdk`、`crates/folio-ffi`、`crates/wiki-core`、`docs/apps/folio` に絞って読んだ。Mote・HUD・wiki-server の同時変更は対象外。
- `cargo test -p harmion-wiki-core -p harmion-folio-ffi`: 77 + 8 件成功。
- `gradle :folio:testDebugUnitTest :folio:lintDebug`: 187 件成功、lint 0 errors / 16 warnings（2026-12-01 21:57）。
- `gradle :folio:assembleRelease`: 成功（R8・JNA・UniFFI の keep ルールでコンパイルは通る）。
- 性能は一時テスト（確認後に削除）で、日本語 2,000 段落・194,890 バイト / 90,890 UTF-16 単位の本文を release ビルドで測った。`inline_spans` 16.5 ms、`parse_document` 11.6 ms、`link_completion` 10.6 ms、`editor_segments` 22.9 ms（いずれもホスト x86_64 の 1 呼び出し）。
- 実機・エミュレータは使えていない（`/dev/kvm` なし、ホストに `adb` なし）。見た目・IME・ジェスチャの断定はしていない。

## 2. 先に直すもの

### 2.1 日本語の表を保存すると落ちる（P0）

`Document` の表セルは UTF-16 オフセットだが、[`replace_table_cells`](../../crates/folio-ffi/src/lib.rs#L780-L791) は `TableCellSpan` の `start` / `end` を変換せずに Rust のバイト位置として使う。`TableEdit.replaceTableCells` はそのまま [`wiki_core::replace_table_cells`](../../crates/wiki-core/src/table.rs#L36-L67) に渡し、`String::replace_range` が非 char 境界で panic する。

一時テストで `| あ | い |` の表を編集すると、次で落ちることを確認した。

```text
end of range should be a character boundary
```

Kotlin 側はこの例外を捕まえていないので、表の保存操作からアプリまで落ちる。`start` / `end` を `Utf16Offsets::byte_at` で変換し、日本語セルの Rust / JVM テストを足す。戻り値を `Option` ではなく `Result` にして panic を境界の外へ出さない。

### 2.2 日本語を含む複数行の埋め込みを解除すると落ちる（P0）

[`embed_removal_range(body, start, length)`](../../crates/folio-ffi/src/lib.rs#L928-L940) は `start` だけ UTF-16 からバイトへ直し、`length` はそのままバイトとして [`wiki_core::embed_removal_range`](../../crates/wiki-core/src/editor.rs#L192-L202) に渡す。呼び出し側は `segment.end - segment.start`（UTF-16）を渡すため、日本語を含む複数行の `!` フェンスでは範囲がずれるか panic する。

10 行の日本語フェンスで、次を確認した。

```text
start byte index 90 is not a char boundary
```

API を `start` / `end` の両方 UTF-16 にして両方を変換するか、`length` を UTF-16 としてバイト長へ直す。単一行の `![[...]]` は行末まで消えるため気付きにくく、複数行のフェンスでだけ出る。

### 2.3 検索の抜粋が NFKC で文字境界を外す（P1）

[`wiki_core::excerpt`](../../crates/wiki-core/src/search.rs#L123-L146) は正規化した文字列で見つけた位置 `at` を、正規化前の `plain` のバイト位置として切り出す。NFKC や小文字化で長さが変わると境界がずれる。`abc㈱` に `株` で radius 0 を渡すと `start byte index 4 is not a char boundary` で panic した。既定の radius 60 でも、長い本文で一致位置が後ろにあれば同じことが起きる。

[`searchHighlight`](../../android/folio/src/main/java/org/harmion/folio/Search.kt#L16-L29) も正規化後の範囲を元の `AnnotatedString` に適用しており、同じ種類のずれを持つ（範囲外なら例外）。正規化位置から元の char 境界への対応表を作るか、元の文字列を char 単位で正規化しながら探す。`Excerpt` のテストに `abc㈱` / `株` を足す。

### 2.4 一覧・検索から別ページを開くと、編集中の本文が保存されない（P0/P1）

`openFromAllPages` / `openFromSearch` は [`openInternal`](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt) を直接呼ぶ。`openInternal` は `debounceJob` を止めて `draft` を新しいページのものに置き換えるが、直前のページの本文を保存しない。`pendingDraft` は残るものの、新しいページで1文字でも打つと `DraftStore` の1件の下書きが上書きされ、前のページの未保存分は失われる。

再現: ページ A を編集 → ドロワーの「すべてのページ」→ ページ B を開く → B を編集。A の直近の入力は保存されず、下書きも B に置き換わる。検索の「作る」は `create` を直接呼ぶため同じ。

`openSaving` と同じく、開く前に現在の下書きを保存する経路へ統一する（origin を保つため `openSaving(id, origin)` のような入口が要る）。`openAllPages` / `openSearch` を離脱とみなして先に保存するのでもよい。ViewModel のテストで「A 編集 → 一覧 → B を開く → A の body が保存される」を固定する。

### 2.5 ホームは競合中のローカル下書きを黙って捨てる（P1）

[`home()`](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt) は `state.externalChange` のとき `finishToHome()` を呼び、`draft`・`externalChange` を消す。戻る（`done`）は外部変更があると閉じないので、同じ「ページを離れる」で挙動が違う。競合を避けるためにホームへ逃げると、ローカルの入力が消える。

外部変更があるときはページに留めて競合バナーを出す、または破棄の確認を1回出す。`DraftStore` の下書きも同時に消すか残すかを決める。

### 2.6 末尾改行の正規化で、閉じるたびに余分な保存が走る（P1）

保存は `normalizeBody(text)` を送るが、`state.draft` は入力そのまま（末尾改行なし）のまま。`done` / `home` / `openSaving` / `createSaving` は `text == page.body`（正規化済み）で比較するため、自動保存が成功していても、利用者が末尾改行を自分で入れていない限り不一致になり、もう一度保存する。

- ページを閉じるたびに同じ本文をもう1回書き、`updated_at` をもう一度進める。
- オフラインだと「保存済みなのに閉じられない」ことがある。
- リンクをタップするたびに `openSaving` が余分な保存をする。

保存成功時に `draft` を `saved.body` に合わせるか、比較を `normalizeBody(draft) == page.body` にする。`done` 後に追加の保存が走らないことをテストする。

### 2.7 token 再取得の再送で request_id が変わっている（P2）

[`saveAttempt`](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt) は `requestId ?: Requests.randomIdHex()` を呼び出しの引数の中で作る。`http_410` / `token_expired` の再帰では `requestId` 引数（null のまま）を渡すため、別の ID で再送される。応答が失われた後の同じ要求の再送で receipt を引き当てる、という意図が満たされない。先頭で `val writeRequestId = requestId ?: Requests.randomIdHex()` を作り、再帰にも渡す。

### 2.8 デイリーをタイトルだけで探す（P1/P2）

`openDaily` / `openDay` は `pages.firstOrNull { titlesMatch(it.title, title) }` で既存ページを開く。今日の日付をタイトルにした普通のページがあると、それをデイリーとして開く。逆に `wiki.period=daily` でもタイトルが日付でないページは対象外。

`wiki.period=daily` と `wiki.date` で探し、普通のページと衝突したときの扱い（同じタイトルのデイリーを作る／確認する）を決める。

### 2.9 テンプレート切替が下書きの自動保存を止める（P2）

`setTemplate` は `debounceJob` を止めるが、書くのは kind だけ。直前 700 ms の本文は次の入力か `done` まで保存されない。kind を書く前に本文を保存するか、kind の後にデバウンスを張り直す。

### 2.10 終了時 flush だけ正規化しない（P3）

`onCleared` の最後の flush は `pending.draft` をそのまま送る。他の保存経路と違い、末尾改行の保証が崩れる。ここでも `normalizeBody` を通すか、正規化を `editContent` の手前へ寄せる。

## 3. 契約・アーキテクチャ

### 3.1 `wiki.period` / `wiki.template` の契約が文書間で食い違う（P1）

コードは [`dailyAttributes`](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt) で `wiki.period=daily`、`wiki.date`、`wiki.template=<雛形の Content ID>` を書く。一方、文書は3通りに分かれている。

| 文書 | `wiki.template` | 雛形 ID |
|---|---|---|
| [core requirements §3.5](../core/requirements.md#35-定期ノートデイリー週次年次) | 種類（`daily` 等） | 記載なし |
| [folio requirements](../apps/folio/requirements.md) | 種類 | `wiki.template_id` |
| [android-design](../apps/folio/android-design.md) | 種類（`daily`） | `wiki.template_id` |
| [status](../apps/folio/status.md) | デイリー行は種類、初回指摘表は「`period` + `template` = 雛形 ID」 | 両方 |
| [core-boundary](../apps/folio/core-boundary.md) | 雛形 ID（新契約） | `wiki.template` |

アプリ間の契約なので、`docs/core/requirements.md` と folio の requirements / design / status を同じ変更で揃える。`wiki.template` を雛形 ID にするなら、種類として読む既存の実装があれば、それがこの値をどう扱うかを確認する。決めるまでは、少なくとも status のデイリー行と初回指摘表の矛盾を消す。

### 3.2 書くだけで読まれない属性（P2）

`create` は `wiki.type=page`、`wiki.schema=1`、`wiki.created_at` を書くが、`Page` / `pageFrom` / 一覧 / 検索 / 表示はどれも読まない。`created_at` はノードが receipt と read view で返す値と重複する。`type` ではテンプレートを区別できない（テンプレートは kind）。

読む予定があるなら、一覧のフィルタや表示を同じ変更に入れる。無いなら書かない。少なくとも `created_at` はノードの値を `Page` に持たせて表示に使う方が一貫する。

### 3.3 `LinkIndex` が native メモリを finalize 任せにしている（P1）

[`LinkIndex`](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L69-L114) は生成時にページ本文を丸ごと Rust へコピーして [`link_graph_new`](../../crates/folio-ffi/src/lib.rs#L635-L658) のハンドルを持ち、解放は `finalize()` の `link_graph_free` だけ。FFI 側はプロセス全体の `GRAPHS` にハンドルを置く。

- finalize は native メモリの増加では走らない。`publish` / `save` / `afterDeletion` のたびに新しいグラフが残り、長いセッションで native メモリが増える。
- 保存のたびに全ページの本文を JNA でコピーし、全リンクを解析し直す。ページ数が多いと保存・購読のたびに重い。

UniFFI の `Object`（`Arc`）にして Kotlin 側を `AutoCloseable` にし、差し替え時に閉じる。あるいはページ単位の追加・更新・削除を受け付ける増分 API にする。`afterDeletion` は現在メインスレッドで `LinkIndex` を作っているので、そこも外へ出す。finalize に頼らないこと、差し替えで古いハンドルが閉じることを JVM テストで固定する。

### 3.4 1キーストロークあたりの FFI 呼び出しが多い（P1）

本文の `TextSegment` に1文字打つと、少なくとも次が本文全体に対して走る。

- `EditorTextRun` の `inlineSpans`（`remember(value.text)`）
- ツールバーの `linkCompletion`（毎リコンポジション）
- `applyTextChange` の `assembleBody`（`layout_editor`）
- `reconcileFolds` の `retainFolds` と `hiddenLineIndices`

各呼び出しは [`Utf16Offsets::new`](../../crates/folio-ffi/src/lib.rs#L145-L177) で本文の全 char を `HashMap` に積む。先の release 計測では 195 KB の本文で `inline_spans` 16.5 ms、`link_completion` 10.6 ms、`editor_segments` 22.9 ms。端末ではさらに遅く、1 MiB の上限では約5倍になる。入力のたびに数十 ms の本文走査が重なる。

- `linkCompletion` はカーソル前の短い窓に `[[` があるときだけ呼ぶ。
- `inlineSpans` はカーソル行（または表示中の行）だけに絞る、行単位の API を足す。
- オフセット変換は全 char の `HashMap` ではなく、char 境界の `Vec` と二分探索にする。ASCII だけなら変換を省く。
- `retainFolds` と `hiddenLineIndices` は1回の呼び出しにまとめる。

`reparseNow` は入力停止 700 ms 後に本文全体を解析し直す。`segments` の形が変わらないときも Parse と `editor_segments` が走るので、フェンス・表・`![[` を含む行が変わったときだけにする。

### 3.5 再解析がダイアログ・フォーカス・折りたたみを壊す（P2）

[`reparseNow`](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt) は形が変わると `foldedSegments.clear()`、`editingTable = null` を行い、新しい `CodeSegment` に `editingCodeSegment` と `codeFocusTick` を設定する。

- 700 ms の待ちが表ダイアログの表示中に来ると、ダイアログを閉じて未保存のセルを捨てる。
- フェンス（3つのバッククォート）を打って考えている間にフィールドが CodeEditor に置き換わり、フォーカスと IME が動く。
- 折りたたみがすべて開く。

ダイアログ表示中は再解析しない。変換は「カーソルがブロックの外に出たとき」またはもっと長い停止後にする。折りたたみは行頭位置で引き継ぐ。フォーカスは勝手に移さない。

### 3.6 引用のまとまりが設計どおりになっていない（P2）

[android-design](../apps/folio/android-design.md) は「連続する引用行は1つの引用としてまとめ、行ごとに印を繰り返さない」とするが、[`LivePreview.blockMarker`](../../android/folio/src/main/java/org/harmion/folio/LivePreview.kt#L60-L95) は各行の `>` を `▎ ` に置き換えるだけ。本文 15sp（Medium）に対して行高 26sp なので、グリフの高さが足りず1本のバーには見えない可能性が高い（実機未確認）。

読み面の [DocumentView の Quote](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt) と同じく、`Document.Quote` の行範囲に対して `drawBehind` で3dpのバーを1本描く。カーソル行は今どおり `>` を出す。

## 4. UI/UX 改善案

### 4.1 ページの上バー

- **ハンバーガーが2つある。** 左の `MenuButton` はドロワー、右の `MenuButton` はページメニューで、contentDescription も両方「メニュー」。右は `MoreVert`（⋮）と「ページメニュー」に変える。
- **タイトルが上バーから消えた。** 本文タイトルがスクロールで隠れると、どのページか分からなくなる。本文タイトルが上に消えたときだけ小さなタイトルを出す（sticky / collapsing）。タップで変更できるようにする。
- タイトルのタップに手掛かりがない。鉛筆アイコンを添えるか、`onClickLabel = "タイトルを変更"` を付ける。メニューの「タイトルを変更」は残す。
- 戻る・ドロワー・状態点・前日/翌日・ページメニューで右側が混む。日付の移動は日付チップにまとめる、ページメニューへ移す、などの整理を検討する。

### 4.2 ドロワー

- **ページのドロワーに検索がない。** ホームとすべてのページには検索アイコンがあるが、ページからは検索へ行けない。`FolioDrawer` に検索を足す（「このページ」節を作るならタイトル変更・雛形・削除も）。
- **すべてのページの「ホーム」が戻るになっている。** `AllPagesScreen` の `onHome = onBack` は `closeAllPages` を呼ぶため、ページを開いたまま一覧へ来るとホームではなくページへ戻る。`viewModel::home` を渡す。
- 用語が「雛形」と「テンプレート」で揺れている。既存 UI は「雛形」、新しいメニューは「テンプレートにする」。どちらかに統一する。
- `ModalNavigationDrawer` のエッジスワイプが本文の左端の選択操作と競合する。ページのドロワーはスワイプを無効にし、ボタンで開く（または端の幅を狭める）。
- ドロワーで検索・一覧・設定へ移ると `EditorScreen` が composition から外れ、スクロール位置・カーソル・undo 履歴・折りたたみ・コード/表の編集中状態が消える。ページごとの UI 状態を ViewModel か `SaveableStateHolder` に持ち上げる。戻ったときに先頭へ戻るのは長いページで特に困る。
- 新しいページ・今日のデイリー・雛形から作るは本文を保存するが、すべてのページ・検索は保存しない（2.4）。

### 4.3 エディタ

- **ツールバーが横に長すぎる。** 40dp × 10 個＋区切りで 360dp を超え、新しいコードブロックとインデントが画面外にある。⋯ の追加メニューに入れるか2段にする。ボタンは 40dp で Material の 48dp を下回る。
- 再解析の挙動（3.5）。700 ms は短い。閉じフェンスの直後にウィジェット化され、フォーカスと IME が動く。
- コードブロックの挿入で、選択があるときのカーソルが閉じフェンスの後ろに置かれる。本文の末尾（閉じフェンスの前）に置く。箇条書きの行では `- ` がフェンス内に入るので、行頭記号を外すか本文の下に挿入する。
- 保存失敗は12spの一文だけで再試行もコピーもない。スナックバーにして「再試行」「コピー」を出す。作成失敗はホームとすべてのページでしか出ないため、検索やページのドロワーから作ったときは何も起きないように見える。アプリ全体のスナックバーを置く。
- 「本文なし」を消したのに、一覧の `PageRow` は本文が空のタイトルを `Outline` 色で暗くしている。理由の分からない無効表示に見える。暗くするのをやめるか、薄いタグを付ける。
- プロパティの行は約39dpで、タップで編集できる手掛かりがない。48dp にし、シェブロンか鉛筆を添える。追加行は末尾だが、設計は右上。キーと値の 0.38 / 0.62 固定は、長いキーで窮屈になる。
- 長いページで IME 表示中にカーソルが隠れる可能性（`BringIntoViewRequester` なし）。実機で確認し、必要なら追加する。
- コードエディタの折り返し行と行番号、横スクロールは前回指摘のまま。

### 4.4 検索・一覧

- 検索結果から戻ると `LaunchedEffect(Unit) { focus.requestFocus() }` が IME を再び開き、結果を隠す。クエリが空のときだけフォーカスする、または明示タップまで待つ。
- 検索・一覧のスクロール位置が、ページを開いて戻ると先頭に戻る。`LazyListState` を画面ごとに保持する。
- ページを開いていない状態で、すべてのページ → 検索 → 結果 → 戻る2回でホームへ行く（一覧に戻らない）。単一の `Origin` では足りないので、画面の戻り先をスタックで持つ。
- `searchHighlight` の正規化位置ずれ（2.3）。全角・合字・結合文字で強調位置がずれるか例外になる。
- 空ページのタグ「空ページ」は残っている。「本文なし」を消した方針と揃えるか決める。

### 4.5 デイリー・雛形

- デイリーの同定（2.8）。
- 雛形が無いときの雛形選択ダイアログは行き止まり。開いているページを雛形にする導線を出すか、ページメニューへ案内する。
- 設定で選んだ雛形が削除されても id が残り、デイリーは空本文で作られる。選択時に解決できない id を消すか「なし」に戻す。
- デイリーのメタ行は「デイリー」だけ。タイトルが ISO 日付なので、必要なら「12月1日」をメタに足す（本文コピーは増やさない）。

### 4.6 アクセシビリティ

- 40dp のツールバー、約39dp のプロパティ行、40dp の検索クリア・日付矢印は 48dp 未満。
- 「メニュー」というラベルが2つある。タイトルのタップには操作名がない。
- 11sp のラベルは文字サイズ200%で確認する。
- 暗色固定は製品判断としてよいが、システムの明色を無視していることを設計に書く。

## 5. 文書の不整合

| 場所 | 内容 |
|---|---|
| [status](../apps/folio/status.md) のデイリー行 | `wiki.template=daily` / `wiki.template_id` のまま。初回指摘表は `period` + `template` |
| [android-design](../apps/folio/android-design.md) §雛形 | `wiki.template=daily` と `wiki.template_id`。コードと違う |
| [requirements](../apps/folio/requirements.md) 属性表 | `template` を種類、`template_id` を雛形 ID。コードと違う |
| [core requirements](../core/requirements.md#35-定期ノートデイリー週次年次) §3.5 | `wiki.template` を種類とする旧契約のまま |
| [core-boundary](../apps/folio/core-boundary.md) §8 | 契約変更を「未決」に残したまま、§9・§10 で決定・実施済み |
| [status](../apps/folio/status.md) の未対応節 | `#^block` の同じ行が2つあり、`![[` 補完が「動く」と「未実装または未確認」で矛盾 |
| [status](../apps/folio/status.md) のテスト数 | 187。現行の unit test も187で一致 |

記録は追記のみなので、決定は core requirements と folio の設計へ移す。

## 6. 推奨する順序

1. **FFI のオフセット**（2.1–2.3）。日本語の表・埋め込み・検索は日常操作なので、リリース前に落ちないようにする。Rust と JVM の両方に非 ASCII の境界テストを足す。
2. **下書きの保存**（2.4–2.6、2.9、2.10）。一覧・検索から開く経路をすべて saving 経由にし、正規化後の本文を draft に戻し、競合中のホームを止める。ViewModel のテストを先に置く。
3. **契約の統一**（3.1）と、書くだけの属性の決着（3.2）。
4. **LinkIndex の寿命と性能**（3.3、3.4）。finalize をやめ、1キーストロークの本文走査を減らす。
5. **UI の整理**（4.1–4.4）。上バーの2つのメニュー、ページのドロワーの検索、すべてのページのホーム、ツールバーの溢れ、引用のバー、プロパティの行。
6. **実機確認**。日本語の表編集・埋め込み解除・検索、引用バーの見た目、再解析時のフォーカス/IME、エッジスワイプ、R8 後の JNA/UniFFI、大きいワークスペースのメモリ。

## 7. 未確認

- 実機・エミュレータでの見た目、IME、ジェスチャ（`/dev/kvm` なし、`adb` なし）。
- `assembleRelease` は通るが、R8 後の JNA/UniFFI を端末で動かしていない。
- 大きいワークスペース（1,000ページ規模）での `LinkIndex` のメモリと保存時間。
- 2端末の同時編集と、保存が重なる状況（implementation-review の残りと同じ）。

## 8. 実装状況（2026-12-01 22:54）

上の指摘のうち、コードと文書へ次を反映した。

- 2.1–2.3: 表セルと埋め込み解除の UTF-16 変換、検索の正規化位置マップを修正した。日本語の表、日本語10行のフェンス、`abc㈱` / `株`、全角混在の長い本文を Rust と JVM のテストに追加した。`searchHighlight` は FFI の範囲を使う。
- 2.4–2.10: 一覧・検索から開く前の flush、末尾改行の比較と draft の正規化、競合中のホームを維持、request_id の再送、デイリーの `period` / `date` 同定、テンプレート切替前の本文保存、終了時 flush の正規化を入れた。
- 3.1: core requirements と Folio の requirements / design / status / core-boundary / daily-note / roadmap を `wiki.period` = 種類、`wiki.template` = テンプレートの Content ID に統一した。`wiki.template_id` は廃止。UI の「雛形」も「テンプレート」に統一した。
- 3.2: 作成時の `wiki.created_at` の書き込みをやめ、日時はノードの read view / receipt を使う方針に合わせた。
- 3.3: `LinkIndex` の finalize 依存は残っている（未対応）。メモリ寿命の設計は別途。
- 3.4: `linkCompletion` の呼び出しをカーソル前 512 文字に限定し、不要な `LinkIndex` 再構築を `publish` / `afterDeletion` で減らした。`inline_spans` の本文全体走査は残っている。
- 3.5: 表・埋め込み・ダイアログ表示中は再解析しない。折りたたみを引き継ぎ、待ち時間を 1200 ms にした。CodeSegment へのフォーカス移動は残っている。
- 3.6 / 4.1–4.4: 引用は連続行を1本の 3dp バーで描き、カーソル行だけ `>` を出す。ページメニューを ⋮ に分け、ページのドロワーに検索を足し、すべてのページのホームを直し、ツールバーを折り返しの 48dp にし、プロパティ行を 48dp + シェブロンにし、空ページの暗いタイトルをやめた。検索の IME 再フォーカスと作成/保存失敗の表示も直した。
- 3.3 の `LinkIndex` 寿命、編集画面のスクロール/undo 保持、`inline_spans` の本文全体走査、実機の見た目・IME は未確認または未対応。

確認: `cargo test -p harmion-wiki-core -p harmion-folio-ffi`（81 + 12）、`:folio:testDebugUnitTest`（202）、`:folio:lintDebug`（0 errors）、`:folio:assembleRelease`。詳細は上の節を参照。
