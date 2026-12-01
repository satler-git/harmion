# Folio Android の UI/UX・仕様適合の調査（2026-12-01）

状態: 記録
対象: Folio Android（`android/folio`）
最終更新: 2026-12-01
正となる実装: [android/folio](../../android/folio)

所有者の指摘（trailing newline、`wiki.template`、空行の引用、コードブロック、本文なし、複数行引用、ページ内メニュー、1行目の高さ、タイトルのタップ、frontmatter）を起点に、コードと仕様を突き合わせた。ここには事実と修正候補だけを残し、仕様変更の決定は置かない。

## 1. 方法

- `android/folio` の UI・状態・保存経路を読み、指摘ごとに原因の行を特定した。
- [requirements.md](../apps/folio/requirements.md)（FR・§4–§5）、[android-design.md](../apps/folio/android-design.md)、[daily-note.md](../apps/folio/daily-note.md)、[core の定期ノート契約](../core/requirements.md#35-定期ノートデイリー週次年次) と照合した。
- `:folio:testDebugUnitTest` は **179 件すべて成功**（2026-12-01）。`:folio:lintDebug` は **0 errors / 12 warnings**（UI のタップ領域・コピーは検出対象外）。
- 実機・エミュレータはこの環境では使えなかった（`adb` の接続先が拒否、`/dev/kvm` なし）。見た目の断定が必要な項目は「要確認」と書いた。

## 2. 指摘された項目

| 指摘 | いまの挙動 | 原因 |
|---|---|---|
| trailing newline するべき | 本文は入力された文字列のまま保存され、末尾に改行が付かない。新規ページの既定本文は `""`。 | 作成・保存のどちらにも正規化がない（[FolioViewModel.create](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L740)、[save](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L1092)）。サーバ側にも正規化はない。 |
| `wiki.template` の既定がおかしい。同梱している？ | デイリーの雛形の既定は `null`。雛形を選んでいない状態で「今日のデイリー」を開くと、**本文が空のページ**が作られ、`wiki.template=daily` と `wiki.date` だけが付く。 | 既定は [SettingsStore](../../android/folio/src/main/java/org/harmion/folio/SettingsStore.kt#L9) の `null`。本文は [openDaily](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L539) の `renderTemplate(...) ?: ""`。雛形を同梱する `res/raw` はなく、アプリ内で `kind=template` のページを作る入口もない（[create](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L764) は `kinds=listOf("wiki")` 固定）。 |
| `wiki.template` は雛形の id であるべきでは | 仕様では `wiki.template` は**定期ノートの種類**（`daily` / `weekly` / `monthly` / `yearly`）で、雛形の id ではない。 | [core の契約](../core/requirements.md#35-定期ノートデイリー週次年次)。名前が雛形 id と紛らわしく、UI でも `wiki.template` と生のキーで出る。どの雛形から作ったかは記録していない。 |
| 引用ボタンは空行でも使えるべき | 選択行がすべて空行だと `toggleQuoteLines` が何もせず返る。箇条書きも同じ。見出しは空行でも付く。 | [Outliner.toggleQuoteLines](../../android/folio/src/main/java/org/harmion/folio/Outliner.kt#L120)、[toggleBulletLines](../../android/folio/src/main/java/org/harmion/folio/Outliner.kt#L50)。 |
| 普通のコードブロックが作れない | ツールバーにコードブロックの操作がない。手でフェンスを打っても、その場ではコードブロックにならず、再オープンまで生のフェンスのまま。 | ツールバーの操作は [EditorToolbar](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2510) にコードがない。本文変更時にセグメントを再解析しない（[applyTextChange](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1695)）。設計も「再解析までウィジェットにならない」と認めている（[android-design §13](../apps/folio/android-design.md#L194)）。表の挿入も同様にない。 |
| 「本文なし」は出さなくてよい | ページのメタ行に `本文なし` が出る。デイリーでは `デイリー · 本文なし` のように重なる。 | [PageChrome](../../android/folio/src/main/java/org/harmion/folio/PageChrome.kt#L168)。 |
| 複数行引用の表示はつなげるべき | エディタのライブプレビューは `>` 行ごとに `▎ ` を出すため、1つの引用が行数分のバーに分かれる。読み面（取り込みの表示）は1ブロックに結合している。 | 行ごとの置換は [LivePreview.blockMarker](../../android/folio/src/main/java/org/harmion/folio/LivePreview.kt#L73)、テストも行ごとを固定（[LivePreviewTest](../../android/folio/src/test/java/org/harmion/folio/LivePreviewTest.kt#L70)）。読み面は [DocumentView の Quote](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L153)。 |
| ページ内でもフルメニューを出せるべき | ページ画面は `ModalNavigationDrawer` を持たず、上バーは戻る・小さいタイトル・接続点・前日/翌日・ページメニューだけ。ページメニューは「タイトルを変更」「プロパティを追加」「ページを削除」だけ。 | [EditorScreen の上バー](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1819)。ドロワーはホームとすべてのページだけ（[HomeScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L345)、[AllPagesScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L463)）。 |
| 1行目の高さが低い？ | 本文が `#` 見出しで始まると、ライブプレビューは文字サイズだけ 24sp に上げ、行の高さは本文の `lineHeight`（中で26sp）のまま。読み面の H1 は 32sp。先頭行だけ詰まって見える可能性が高い。 | [LivePreview.headingStyle](../../android/folio/src/main/java/org/harmion/folio/LivePreview.kt#L100) に行の高さがない。[EditorTextRun](../../android/folio/src/main/java/org/harmion/folio/EditorTextRun.kt#L108) は [BodyTextSize](../../android/folio/src/main/java/org/harmion/folio/BodyTextSize.kt#L10) の 26sp。読み面は [DocumentView.headingLine](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L218)。**実画面での確認が必要。** |
| タイトルをタップで変更できるべき | ページ本文の大きいタイトルはただの `Text`。変更は右上のメニューからだけ。 | [PageHeader](../../android/folio/src/main/java/org/harmion/folio/PageChrome.kt#L142) はクリック不可。変更の入口は [ページメニュー](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1855)。 |
| frontmatter の挙動が好みでない | Android は frontmatter を一切解析しない。`---` で始まる本文は通常の段落として `---` ごと表示される。属性は frontmatter ではなくプロパティ面に出す方針（D-14）だが、そのプロパティ面も一部だけ。 | Android に frontmatter の実装はない（検索して 0 件）。`---` はブロック開始として扱われない（[document.rs の is_block_start](../../crates/wiki-core/src/document.rs#L656)）。プロパティ面は [visibleProperties](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L33) が `wiki.template` / `wiki.date` と `user.*` だけ。 |

### `wiki.template` の補足

- 「同梱しているか」の答えは **していない**。アプリにもノードにも既定の雛形はなく、初回は「使う雛形: なし」になる。
- 雛形を選んでいても、そのページが削除されると設定には id が残り、デイリーは空本文で作られる（設定画面は解決できない id を「なし」と表示するが、保存値は消さない。[SettingsScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2968)）。
- 「今日のデイリー」はタイトルの一致だけで既存ページを開く（[openDaily](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L535)）。日付タイトルの普通のページがあると、それをデイリーとして開いてしまう。逆に `wiki.template=daily` でもタイトルが日付でないページは矢印の対象にならない。
- `wiki.template` を雛形 id に変えるなら core の契約変更になる。雛形の出所を残したいだけなら、`wiki.template` は種類のままにして別の属性（例: `wiki.template_id`）を足す選択肢がある。**どちらにするかは未決。**

## 3. 追加で見つかった UI/UX の問題

### ナビゲーション

- 検索や「すべてのページ」からページを開くと履歴が空になり（[pushHistory](../../android/folio/src/main/java/org/harmion/folio/Navigation.kt#L7) は `current == null` で空を返す）、戻ると**ホーム**へ行く。検索結果や一覧へ戻れない。`open` が `search=false` にするため、検索画面自体も閉じる（[open](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L669)）。
- ページ内にホーム・検索・一覧・設定への入口がない。リンクを辿った後は戻るを何度も押すしかない。
- 上バーの小さいタイトル（12sp）と本文の大きいタイトル（26sp）が重複している。上バーは戻ると接続点だけにし、タイトルは本文側に寄せる、または上バーのタイトルをタップで変更にする、といった整理が要る。

### リンク

- 同名タイトルが複数あると `LinkIndex.resolve` は `null` を返す（[Page.resolveLink](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L92)）。本文のリンクをタップすると、解決できない＝未作成とみなして**同じタイトルのページをさらに作る**（[EditorScreen の onOpenLink](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2079)）。仕様は候補選択 UI（§4.5）なので、データを増やす側に倒れている。
- 未作成リンクの破線下線がない。ライブプレビューは解決済み・未作成を区別せず同じ下線（[LivePreview の LINK](../../android/folio/src/main/java/org/harmion/folio/LivePreview.kt#L98)）。設計は破線（[android-design §6](../apps/folio/android-design.md#L68)）。
- リンク先の一覧・チップでも空ページを視覚的に区別しない（設計 §6）。
- 別名（`wiki.aliases`）を一切読まない。リンク解決も検索もタイトルと id だけ（[Page](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L210)、[Search](../../android/folio/src/main/java/org/harmion/folio/Search.kt#L38)）。属性面にも出ない（`visibleProperties`）。FR-21 と §5.1 の Must/Should に反する。

### ページの種類と属性

- Android は `wiki.type` / `wiki.schema` / `wiki.created_at` を書かない。作成時は `title` と `updated_at` だけ（[create](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L764)）。読み込みも `title` / `updated_at` 以外を属性として保持するだけ（[pageFrom](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L223)）。
- そのためページ・スニペット・雛形を `type` で分けられず、ホーム・すべてのページ・検索にスニペットも雛形も同じ一覧で出る。`isTemplate` は kind だけ（[Page.isTemplate](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L20)）。スニペット一覧・使用箇所・format/language/kind フィルタはない。§4.8・FR-17。
- 未知の `wiki.schema` を読み取り専用にする検査がない（§4.7）。
- 1MiB の保存上限を表示・検査しない（§4.1）。
- `user.*` 以外の属性は文字列としてしか扱わず、型（数値・真偽・日付）で編集できない。`user.*` のキー補完もない（設計 §16）。

### エディタ

- ツールバーにコードブロック、表、斜体、番号付きリスト、タスクリスト、水平線がない。モックの「⋯」に相当する追加メニューもない。カーソル時は**見出し・太字・リンクが消えて**折りたたみ・上下移動に置き換わり、選択時は逆に折りたたみ・移動が消える（[EditorToolbar](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2523)）。
- 保存失敗は 12sp の一文だけで、再試行もコピーも下書き導線もない（[notice](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1801)）。再試行の行は接続失敗のときだけ（[StatusRow](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1925)）。§8.4 に反する。
- ツールバーのボタンは 40dp、埋め込みキャップの「⋯」は文字に 8×2dp の余白だけで、タップ領域が小さい（[ToolbarTextAction](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2624)、[CapFrame](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L588)）。Material の 48dp を下回る。
- コードブロックの読み面は上下に 32dp ずつフェンス分の空白を確保する（[CodeView](../../android/folio/src/main/java/org/harmion/folio/CodeBlock.kt#L149)）。行番号は折り返し行に追従せず、横スクロールもない（[CodeEditor](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1444)）。
- 本文が1つの `verticalScroll` の中に複数の `BasicTextField` として並び、カーソルを画面内へ寄せる処理がない（`BringIntoViewRequester` なし）。長いページで IME 表示中にカーソルが隠れる可能性がある。**要実機確認。**
- ページを開くと常に編集状態で、読み面と編集の切り替えがない。設計どおりだが、閲覧だけしたいときの逃げ道がない。
- 新規ページ作成後は本文にカーソルを置くだけで、タイトルは確定済みの表示のまま。タイトルを直すにはメニューへ戻る。

### 一覧・検索・設定

- 一覧はページ・スニペット・雛形を混ぜ、`type=page` で絞らない（[AllPagesScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L447)）。ホームの最近も同じ。
- 検索はタイトルと本文の部分一致だけで、別名・種類・属性条件を扱わない（設計 §24 の Query 相当のフィルタがない）。C-10 待ちは承知のうえで、UI 側にもフィルタの置き場がない。
- 設定にコードの折り返し、折りたたみの既定、索引の再構築、未同期件数、失敗した保存の再試行がない（設計 §26）。実装はデイリーの雛形・文字サイズ・箇条書き継続・ノード状態・アバウトだけ（[SettingsScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2964)）。
- 「すべてのページ」の月見出しは `wiki.updated_at` がない古いページで平坦になる（既知）。日付は年を出さないため、年をまたぐと区別しにくい。

### その他の表示

- ページのメタ行は `デイリー · 本文なし · 関連 3 · リンク元 2` のように性質の違う情報を1行に詰める（[PageMetaLine](../../android/folio/src/main/java/org/harmion/folio/PageChrome.kt#L160)）。
- 空ページ（タグ）の「空」は検索・補完では意味があるが、ページ面の「本文なし」と二重になる。
- 取り込みの `!{{ ... }}` と `![provider(...)]` は生のマーカー表示だけ（[MarkerEmbed](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L342)）。FR-18・FR-57 の Must 未達（実装状況にも記載あり）。
- `!` フェンスで id のないブロックは「コード」として表示されるが、編集も snippet 化もできない（[FenceEmbed](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L475)）。FR-15・FR-16・FR-38 の Must 未達。
- 取り込み結果のキャッシュ、provider の一覧・接続状態がない（FR-19・FR-20 の Must）。

## 4. 仕様との差分（Must を中心に）

| 仕様 | 状態 | 根拠 |
|---|---|---|
| §4.1 `type` / `schema` / `created_at` を保存 | 未達。作成時に `title` と `updated_at` だけ | [create](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L764) |
| §4.5 同名タイトルのリンクは選択 UI | 未達。解決できず新しいページを作る | [EditorScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2079) |
| §4.7 未知 schema は読み取り専用 | 未達。schema を読まない | [Page](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L223) |
| §4.8 一覧は `type=page` のみ、snippet は別一覧 | 未達。混在 | [AllPagesScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L447) |
| §5.1 別名でリンク解決 | 未達。タイトルと id だけ | [Page.resolveLink](../../android/folio/src/main/java/org/harmion/folio/Page.kt#L92) |
| §5.4 `!` フェンスの snippet 化と正規形 | 未達。Android は変換を呼ばない | `convert_fence` は `wiki-server` にだけある |
| §5.4 kind の Write 権限検査 | 未達 | 変換自体がない |
| FR-15/16/38 snippet の作成・編集・正規形 | 未達 | 同上 |
| FR-18 解釈の表示 | マーカーのみ | [MarkerEmbed](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L348) |
| FR-19 埋め込みキャッシュ | 未実装 | 実装状況 §4 |
| FR-20 provider 一覧・状態 | 未実装 | 実装状況 §4 |
| FR-21 検索（別名・種類） | 別名なし、種類は印だけ | [Search](../../android/folio/src/main/java/org/harmion/folio/Search.kt#L38) |
| FR-24 状態表示（未送信・埋め込み） | 一部 | [StatusDot](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L1074) |
| FR-56 デイリー生成 | 動くが雛形の既定・同梱・雛形の作成入口がない | [openDaily](../../android/folio/src/main/java/org/harmion/folio/FolioViewModel.kt#L539) |
| FR-57 デイリーのセクション合成 | 未実装（マーカー） | [MarkerEmbed](../../android/folio/src/main/java/org/harmion/folio/DocumentView.kt#L342) |
| FR-58 雛形の変数・書式・検証 | 一部。`{today}` / `{yesterday}` / `{title}` と一部の strftime だけ。未知の変数は残る、許可外の指定子を止めない、コード内を除外しない | [Template](../../android/folio/src/main/java/org/harmion/folio/Template.kt#L13) |
| 設計 §16 プロパティの型・読み取り専用表示・キー補完 | 一部 | [PropertiesSection](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L2666) |
| 設計 §20 検索フィルタ | 未実装 | [SearchScreen](../../android/folio/src/main/java/org/harmion/folio/FolioApp.kt#L866) |
| 設計 §25 雛形の書式（許可制・生成停止） | 未達 | [Template](../../android/folio/src/main/java/org/harmion/folio/Template.kt#L13) |
| §13 frontmatter（template / date） | エクスポートに出さない、インポートで読まない | [export.rs](../../apps/wiki-server/src/export.rs#L165)、[import.rs](../../apps/wiki-server/src/import.rs#L91) |

FR-03 の目次・見出しアンカーは Android に実装がない。GUI 向けの要件か Android にも要るのかは要件側で確認が要る。

## 5. 修正候補と順序（ID は roadmap で決める）

### P0 — 操作が破綻している・データを増やす

1. **ページ内のグローバル導線**: ページ画面にもドロワー（ホーム、検索、すべてのページ、今日のデイリー、雛形から作る、同期、設定、新規）を出す。離れる前に下書きを保存する。検索・一覧から開いたページの戻り先を元の画面にする（履歴に画面も積む）。
2. **デイリーと雛形**: 雛形未設定でデイリーを作るときの振る舞いを決める（空ページを作らない、既定の雛形を同梱する、作る前に雛形を作らせる、のいずれか）。アプリ内で `kind=template` のページを作れるようにする。雛形 id の dangling を掃除する。`wiki.template` の表示名を「種別」などにする。雛形の出所を残すなら属性を分ける。
3. **同名リンク**: 解決できない理由が「未作成」か「同名複数」かを分け、同名なら選択シートを出す。タップで複製を作らない。
4. **trailing newline**: 作成時と保存時に本文末尾を1つの改行に揃える（既存の複数改行は壊さない）。カーソル・選択・差分への影響をテストする。サーバ側で揃えるかアプリ側かの決定が要る。
5. **ツールバー**: 空行でも引用・箇条書きを付ける。コードブロック（言語選択つき）と表の挿入を追加する。入力したフェンスを確定時に再解析して、再オープンなしでコードブロックにする。
6. **タイトル**: 本文のタイトルをタップで変更ダイアログを開く。上バーの重複タイトルを整理する。
7. **表示ノイズ**: `本文なし` を消す。デイリーのプロパティ行（`wiki.template` / `wiki.date`）はメタ行に畳む。
8. **複数行引用**: 連続する `>` 行を1つの引用として描く。行ごとの `▎ ` をやめ、ブロック全体に1本のバーを引く。テストを「結合」に変える。
9. **frontmatter**: 期待を決める。案は (a) 貼り付け・インポート時に属性へ変換して本文から除く、(b) 本文では常に隠す、(c) プロパティ面だけ直す、(d) export/import の往復を直す。現状はどれでもない。

### P1 — 仕様適合と読みやすさ

- 属性の必須キー（`type` / `schema` / `created_at`）を書く。未知 schema を読み取り専用にする。保存上限を示す。
- 別名を読み・検索・解決・編集に載せる。未作成リンクを破線にし、空ページを一覧で区別する。
- snippet を一覧から分け、ホストからの snippet 化（`!` フェンス）と正規形を実装する。
- 保存失敗に再試行と下書きの導線を出す。IME 表示中にカーソルが見えるようにする。
- 見出しの行の高さを読み面と揃える（H1: 32sp など）。タイトル直下の余白を確認する。
- プロパティ面を設計 §16 に寄せる（キーの短縮表示、型、読み取り専用の印、キー補完、他アプリ属性の折りたたみ）。
- コードブロックの余白・行番号・折り返しを直す。タップ領域を 48dp に揃える。
- 検索フィルタの置き場を作る。provider の一覧・状態と埋め込みキャッシュを入れる（FR-19・20）。
- 雛形の変数を仕様どおりに増やし、許可外は生成を止める。

### P2 — 磨き込み

- 目次（FR-03 の適用範囲を確認）、タスクリスト・脚注・数式（FR-32）。
- 設定の不足項目、日付の年表示、月見出しのないページの扱い。
- 一覧・検索の種類の印（スニペット・添付）。

## 6. 確認したいこと

- **frontmatter**: 何が気に入らないか。本文で `---` を見たくないのか、貼り付けた YAML を属性にしたいのか、export/import の往復か、プロパティ面の見せ方か。
- **`wiki.template`**: core の「種類」のままにして表示だけ直すか、契約を変えて雛形 id を持たせるか。
- **trailing newline**: アプリで揃えるか、ノード／サーバで揃えるか。空ページを `""` のままにするか `"\n"` にするか。
- **1行目の高さ**: 実機のスクリーンショットがあると確定できる。見出し先頭行か、タイトル直下の余白か。

## 7. 検証ログ

```sh
nix develop .#android --command bash -lc \
  'cd android && gradle :folio:testDebugUnitTest :folio:lintDebug --offline -q'
```

- `:folio:testDebugUnitTest`: 179 tests, 0 failures, 0 errors（2026-12-01）。
- `:folio:lintDebug`: 0 errors, 12 warnings（targetSdk、依存、Compose の Modifier 既定値、バックアップ、アイコン、KTX など。UI の操作領域は検出されない）。
- 実機: `adb connect 192.168.0.8:40345` は `Connection refused`。`/dev/kvm` がないためエミュレータも未起動。見た目の断定は実機で行う。
