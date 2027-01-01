# Folio の実装状況

状態: 実装済み / 対象: Folio（Desktop GUI・Android・共有基盤） / 最終更新: 2026-12-31
正となる実装: [android/folio](../../../android/folio)、[apps/wiki-gui](../../../apps/wiki-gui)、[apps/wiki-server](../../../apps/wiki-server)、[crates/wiki-core](../../../crates/wiki-core)、[apps/wiki-lsp](../../../apps/wiki-lsp)、[apps/wiki/nvim](../../../apps/wiki/nvim)

Folio は、読む・書く・参照するが一通り動く段階にある。Desktop GUI は Folio シェルが既定で閲覧・編集・外部 Neovim の副経路を持ち、Android は本文と取り込み先のその場編集（全ページエディタ）まで実装済み。Desktop の Folio シェルには編集面・添付・削除・IME 対応・箇条書きガター/折りたたみ・タスクリスト・インデントガイド・埋め込みのリンク解除・Elyx モックに寄せるデザイン修正・モック監査の P0/P1 修正に加え、W-12 の複数ウィンドウ・`ViewState` 分離・`Ctrl+Shift+T` の閉じたタブ履歴・起動時の複数ウィンドウ復元まで入り、2026-12-24 に旧シェルを削除して既定のシェルになった。2026-12-23 のモック寄せで、タブバー 42px・タブ 36px、アイコン（現在は Lucide）、`Ctrl+I` の `user.*` プロパティ表示、ホーム/リンクの中央寄せカードグリッド、ページのサムネイル（プレースホルダ）、表・コードの調整を入れた。さらに 2026-12-23 の実UIフィードバックで、カード4辺18pxパディングとオーバーフロー時のみの下端フェード（画像帯 88→48px）、カード間16px/由来境界32pxと下120px、表の外枠・縦罫線、ブロック角丸10pxと下端ボーダー統合、インデントガイドの親マーカー基準を入れた。W-11 の残りは将来の検討とする埋め込み解除の2択確認ダイアログ、および 2-hop 子の行間重複（P2）・`user.*` 編集・ガイドのタブ/スペース混在近似（`Ctrl+E` ヒントはキー処理を配線しないため表示しない）。2026-12-24 にカレンダー案Dとネスト埋め込み Variant 1 改（背景・字下げなし、左 `[` ブラケット、フォーカス階層のみ `accent`、狭い窓の24px帯）を実装し、`type.elyx` と正本モック（embed / editor / home / links / palette / inspector / dialogs / interpreter）を同期した。Interpreter 結果の折りたたみと、パレットの「Neovim で開く」（アクティブページを flush して外部 Neovim で開く任意の副経路）、パレットの「そのままコピー」「展開してコピー」、コマンド語でも作成行を併記する変更も追加した。W-12 の残りは共有 Undo/Redo。リンク・取り込み・スニペット・解釈・検索の共有基盤も動く。残りの中心は snippet 変換の1回保存化（W-10）、W-12 の Undo。保存 worker・C-8 のサーバ契約・購読（W-4）は 2026-12-25 に実装した。標準検索 API への Folio と Mote の接続も完了した。2026-12-30 に Wiki の Interpreter を v2 へ移行し、`wiki-server` の built-in 3 Provider・単一 WS 多重化・共有 `RefreshGate`、`wiki-gui` のローカル橋渡し・`displays[]`・`no_cache`・ピン留め・409 再取得・キャンセル、`wiki-lsp` の manifest 駆動補完・Hover・Signature Help・診断（501 フォールバック）を実装した。続く W-13 で built-in Provider を `wiki/links` / `wiki/outline` / `wiki/transclude` に統一し、`wiki/links` の `include` / `limit` / `partial`・時刻非依存ソート、全3種の厳格入力検証、Folio GUI の汎用引数パーサを実装した（`wiki/backlinks` は廃止）。2026-12-31 に設定を `harmion-settings` の単独 kind へ移行した。`wiki-server` は `settings_get` / `settings_update` で全 `harmion-settings` Content を決定論的にキー単位マージし、更新は先頭候補（無ければ本文空で新規作成）へ変更キーだけを書き、409 は最新 revision を再読込して変更キーだけを再適用する。Desktop と Android は `harmion.timezone` / `harmion.day-start` から `today`・`{now}`・更新日時・次の日次境界タイマーを計算し、設定画面からテンプレート・タイムゾーン・開始時刻・ホーム既定を編集できる。旧 `folio-settings`・旧「設定」タイトル探索・`wiki.schema = 1` の設定マーカー・`user.*` フォールバックは削除した。

2026-12-26 の実機フィードバック修正で、`Ctrl+Shift+N` の新規ウィンドウ、`Ctrl+Alt+N` のアクティブタブ切り出し、`Ctrl+V` のクリップボード画像貼り付け（Wayland `wl-paste`／X11 `xclip`）、本文画像の最大高引き下げ（180〜400px、原寸超え禁止は維持）、画像持ち出しメニューの外側クリック・`Esc`・スクロール・別操作での閉鎖、ホームカードの実サムネイル（220×220・高さ128px・`contain`）、更新順の `Summary.updated_at` ソート（サーバの node 文字列タイムスタンプ解釈を含む）、複数行抜粋（160文字まで）、ツールチップの1行化、全ページ作成経路の本文空統一、未作成カードの「未作成」ラベル削除、`Ctrl+F` の `Enter`/`Shift+Enter` 移動・アクティブマッチへのスクロール追従・クローズ時の検索語/置換語句クリアを実装した。

この文書が Folio の実装状況の唯一の場所。要件は [requirements.md](requirements.md)、Desktop の設計は [design.md](design.md)、Android の設計は [android-design.md](android-design.md)、取り込みと合成の整理は [composition.md](composition.md)、デイリーは [daily-note.md](daily-note.md) を参照する。

## 1. 概要

| 面 | 状態 | できること | 主な制約 |
|---|---|---|---|
| `crates/wiki-core` | 実装済み | リンク・`!` フェンス・取り込み・見出し・正規形・文書ブロックの解析、リンク索引（embed 除外）、箇条書きガター/タスク/保護行判定 | UI を持たない |
| `apps/wiki-server` | 実装済み | Unix socket JSON-RPC、node 正本での保存、スニペット変換、Interpreter v2 ローカル橋渡し（list/describe/watch/call/cancel）、built-in Provider の単一 WS 多重化と共有 RefreshGate、検索（ノード接続時）、エクスポート、添付の保存・取得・GC | `serve --node` 必須。ローカル JSON／fixture モードと `import` は廃止。検索はノード接続時のみ |
| Desktop GUI | 実装済み（閲覧） | シェル、検索、タブ、目次、ページ情報、2-hop、Markdown、Neovim 連携、オフラインキャッシュ | **本文のインライン編集は無い**（W-11 で作り直す） |
| Desktop GUI（Folio） | 一部実装（Folio シェルが既定） | 常設クロームなし、800px 本文、42px 上端予約、タブバー 42px/タブ 36px、Lucide のアイコン、複数タブとタブごとの履歴、`ContentId` ごとのバッファ（複数ウィンドウで共有）、複数ウィンドウとウィンドウごとのタブ・履歴・モーダル・フォーカス、`Shift`＋クリックの新ウィンドウ、`Ctrl+Shift+T` の閉じたタブ履歴（全ウィンドウ共有・上限50件・永続化）、起動時の複数ウィンドウ復元、800ms 自動保存と再試行、ウィンドウ終了時の保存、表セルのその場編集、auto-surround、コードブロックのクロームと直接 `tree-sitter` の単一パイプラインによるハイライト（独立 `SyntaxPalette`、組み込み16言語（Nix を含む）＋ledger/hledger）、埋め込みの表示と深さ1–2のその場編集、Interpreter（`![provider(args)]`）の表示と再実行、本文リンクの遷移、同名リンク選択の「今後もこのページを開く」によるリンク正規化、`Ctrl+I` のメタ情報・プロパティ、タイトル編集、競合の検出と下書きの2操作（読み直す／この端末の下書きで上書き）、ホーム（`Ctrl+T` の一時タブと6列カード）、本文下のリンク・2-hop 領域、コマンドパレット（`Ctrl+K`。検索時のみ `ホーム` コマンドで一時ホームへ）、日付オーバーレイとカレンダー、`Ctrl+D` の今日のデイリー、箇条書きガター・折りたたみ・タスクリスト・インデントガイド、17 色トークンのテーマ＋独立したコード用 `SyntaxPalette`、フォント（IBM Plex Sans JP / Monaspace Argon）、IME preedit 中の再装飾・ショートカット抑止、表・コード・埋め込み・Interpreter・幅広画像のブレイクアウト、`Ctrl+I` からの削除確認ダイアログ、添付画像のインライン表示と全画面ライトボックス・ドラッグ＆ドロップ挿入、Elyx モックに寄せたデザイン修正（同名リンク選択、本文タイポグラフィ、snippet 埋め込みの行番号付きプレビュー、埋め込みフォーカスのキャップ枠と完了チェック、表セル・リンク・日付オーバーレイの色、削除アクションの文言、埋め込みのリンク解除（単純解除））、実UIフィードバックによる磨き込み（カード4辺18pxパディング・オーバーフロー時のみの下端フェード・画像帯の可変高、カード間16px/由来境界32px・下120px、表の外枠と縦罫線、ブロック角丸10pxと下端ボーダー統合、インデントガイドの親マーカー基準）、実UIフィードバック第2弾（埋め込み折りたたみ4隅角丸・フォーカス時キャップ背景のみ・深さ3折りたたみ・メニュー2項目、タブ矢印コントラスト、パレット区切り線/面選択/見出し#アイコンとH1-H3、カレンダー今日テキスト/5・6週可変/ドット余白、選択ダイアログ・削除キャンセル・ライトボックスの面/スクリム/ボタン位置、インスペクタ素の行/テキスト日時/分統一）、実UIフィードバック第3弾（Lucide 移行、カレンダー復帰ボタンを別月のみ `LocateFixed` 表示、pending 添付 Option B・未解決埋め込み Option C、pending→画像のスクロールアンカー補正、シェブロン背景を開閉で統一）、カレンダー案D、ネスト埋め込み Variant 1 改と正本モック同期、Interpreter 結果の折りたたみ、旧シェル削除と Folio 既定化、パレットの「Neovim で開く」、パレットのコピー2種とコマンド語での作成行併記 | W-11 の残りは 2-hop の子の行間重複（P2）、`user.*` の編集/追加/削除、ガイドのタブ/スペース混在近似（`Ctrl+E` キーヒントは配線しないため表示しない）。W-12 の残りは共有 Undo/Redo（anti-webui の Undo 履歴が `EditorRef` 単位で、未編集の別ウィンドウの `Ctrl+Z` が他ウィンドウの編集を戻す）。任意のウィンドウを閉じる順序で独立して閉じられ、`Ctrl+Shift+T` は元のウィンドウへ戻し、元が無ければ再作成する。`Shift`＋クリックの heading fragment は Current と NewWindow の両方で適用する。リンク解除は Android と同じ単純解除で、フラグメント付き埋め込み・深さ3・深さ4以上のリンクフォールバック・読み取り専用プレビュー内のネスト埋め込み・未解決 Interpreter・未接続/エラー行は解除できない（要件 §5.3 も単純解除に合わせて更新済み。2択確認は将来の検討）。箇条書きガター/折りたたみ・タスクリスト・インデントガイドは実装済み（制限付き: 折り返し行は最初の視覚行のみ、PageUp/Down は隠れ行をスキップしない、Code/Table/Embed を子に含む項目は fold 不可、埋め込み内は fold なし、ヒットエリアは 16/18px、省略記号は非編集ウィジェット）。添付は `Ctrl+V` の画像貼り付け（Wayland `wl-paste`／X11 `xclip`）を実装済み。残制限は生 `image/*` MIME ドロップ・SVG の寸法・node backend の添付は画像（`image/*`）のみ（幅広画像のブレイクアウトは実装済み）。ホーム/リンクのカードは `Summary.thumbnail` があれば実画像を高さ128px・`contain` で表示する。IME preedit 中に保留した install は dirty／save_generation を確認し、保留中の編集があれば破棄する。削除の入口は `Ctrl+I` のアクティブページのみ。フォントは Regular と SemiBold を同梱（SemiBold は `WIKI_SANS_SEMIBOLD_FONT` として登録）。インスペクタの `user.*` は read-only で編集・追加・削除は未実装。設定モーダルは `harmion-settings` の `folio.daily-template` / `folio.new-page-template` / `folio.home-sort` / `harmion.timezone` / `harmion.day-start` を編集し、タイムゾーンと開始時刻は検証して不正値を拒否する。表・コード・埋め込み・Interpreter は本文 800px 内（幅広画像のみブレイクアウト）。デイリーは `wiki.period=daily` / `wiki.date` / `wiki.template` を書き、`folio.daily-template` が指すテンプレート Content を `{変数|フィルタ}` で展開して生成する。保存と購読は worker 経由、その他の `WikiSource` は同期 RPC。パレット/カレンダーのスクリムは全画面のまま（モックは上端42pxから）で濃度も差がある。競合の解決はノードアプリで、Linux に入口が無いため Desktop からの誘導は未実装 |
| Android | 実装済み（編集） | ホーム、一覧、検索、ページ面（本文、リンクパネル）、デイリー生成と前日/翌日、タイトル変更、プロパティ、本文編集、本文リンクのタップ、折りたたみ・上下移動、undo/redo、表、埋め込み、collection、下書き、下部ナビのメニュー（ページ操作・移動）、IME 中の戻る・メニュー、タスクリスト・取り消し線、行末タップ、検索欄の安定したカーソル、frecency 候補と今日のデイリー、読み取り面の取り消し線・タスク、クラスタ同期の harmion-settings（テンプレート・タイムゾーン・開始時刻）、collection 条件編集、表のセル直接編集と IME 上の表ツールバー | ドラッグ並べ替え・競合解決の入口などが未 |
| `apps/wiki-lsp` | 実装済み | 診断・定義・参照・補完・hover・signature help。provider 情報は `wiki-server` の manifest カタログ（list/describe/watch）から取得し、501 では provider 機能だけ縮退 | 書き込みをしない |
| `apps/wiki/nvim` | 実装済み | `wiki://` バッファ、保存、自動保存、LSP 起動 | 位置同期は GUI → Neovim の一方向 |

## 2. 共有基盤

### `crates/wiki-core`

- `!` フェンスの解析（preset・language・kinds、正規形 `preset|kinds||id`）、`[[target|label]]`、`![[target]]`、`![provider(args)]`、`!{{ query }}`。
- Markdown の見出し抽出、コードフェンスのマスク、リンク索引（outgoing・backlinks・2-hop）。
- 文書ブロックモデル `Document` / `Block`（行範囲・バイト範囲・表セル・埋め込み）。Desktop は crate を直接使う。
- インライン span（太字・斜体・コード・`[[link]]`）と、フェンス・インラインコードを避けるリンク抽出。
- 引用・箇条書き・インデント・リスト継続・行頭 Backspace の編集規則。埋め込み解除の行範囲（`embed_removal_range`）。
- 箇条書きガター・折りたたみ・タスクリスト・インデントガイド（`list_controls.rs`。Android の `ListControls.kt` / `Outliner.kt` / `EditorTextRun.kt` から移植）。タスク項目の判定（`- [ ]` / `- [x]` / `*` / `+`）と切替、`ListControl`、実線/破線のインデントガイド、`reveal_folds`、`guide_offset_em`、`protected_block_lines` を持ち、`outline_edit` の fold と boundary ヘルパを共有する。3状態のタスクサイクル `cycle_task_at`、親項目探索 `outline_parent_at`、全折りたたみ候補 `foldable_outline_starts`、インデント／サブツリー移動後の fold 写像ヘルパーを追加し、保護ブロックを子孫・兄弟として扱わない。ガイドの所有者付き `indent_guides_with_owners`（`owner_start` と `foldable`）と、折りたたみ配下のリスト項目数を返す `folded_hidden_item_count`（空白行・継続行・保護行を除く全子孫のリスト項目数）を追加した。
- リンク索引 `LinkIndex` は embed を除外する。bare URL は直前が ASCII 英数字または `_` のとき開始しない。
- `protected_block_lines` は文書解析が失敗したとき、閉じフェンス／未閉じの EOF、行全体の embed、`|` で始まる表行を保守的に保護する。`task_item_at` / `toggle_task_at` / `toggle_task` は保護行を拒否する。
- 115 テストが通る（2026-12-22）。

### `crates/folio-ffi`

- `wiki-core` の文書セマンティクスを UniFFI で公開する（`libfolio_core`、Kotlin package `org.harmion.folio.core`）。
- `parse_document`、`normalize_body`、`inline_spans`、`parse_links`、`toggle_bullet` / `toggle_quote` / `indent_selection` / `backspace_outdent` / `continue_list`。オフセットは UTF-16 に変換して返す。
- `ListControl` / `list_control_for_line` / `visible_list_controls` を公開し、Android の `FolioDocuments.kt` / `ListControls.kt` が core の protected 判定と `hasChildren` を共有する（Android のビルド検証は環境上未実施）。
- **Folio だけ**がリンクする。SDK（`crates/client-ffi`）は依存しない。

### `crates/client-ffi`（Android SDK）

- App API のデータプレーンだけ。文書解析・`wiki-core` 依存を持たない。
- Mote と Folio が共有する。Folio は `:sdk` に加えて `libfolio_core` を同梱する。

### `apps/wiki-server`

- Unix socket の JSON-RPC。`list` / `open` / `workspace` / `search` / `save` / `status` / `create_page` / `create_snippet` / `convert_fence` / `delete` / `update_meta` / `transclude` / `export` / `conflicts` / `provider_list` / `provider_call` / `interpreter-list` / `interpreter-describe` / `interpreter-watch` / `interpreter-call` / `interpreter-cancel` / `attachment_put` / `attachment_get` / `attachment_gc`。`interpreter-*` はノードの Interpreter v2 App API へのローカル橋渡しで、snake_case 別名も受け付ける。watch は最大20秒の long-poll、call/cancel は別接続で実行する。ソケットの1行上限は 16 MiB で、上限付き読み取り（`fill_buf` / `consume`）によりメモリ確保前に検出して 413 を返す。UTF-8 不正は 400。
- リンク解決は `transclude::LinkResolver` / `LinkView` に統一した。`list` / `workspace` / provider が同一索引（タイトル・別名→id を O(N) で1回構築、`id:` と `#fragment` を除去、曖昧なタイトル／別名は未解決、embed は links/backlinks から除外、自己リンクは outgoing に含めて backlinks には含めない）を使う。
- Export は添付 Content の属性（`attributes` / `kinds` / `rev` / `created` 等）と原本 `originals/<hash>` を扱う。Export は原本が取得できない attachment を manifest に `present:false` で記録し、JSON の binary は base64 にする。wiki-server の取り込み（import）は廃止し、取り込みは `apps/notes-import` で行う。
- 取り込みは深さ3と循環打ち切りを検査し、見出しと正規形フェンスを展開する。表示できる範囲はノードのスナップショット（アプリに見える Content）に従う。
- `!` フェンスは保存時に snippet へ抽出し、ホストを正規形へ置き換える。`save --auto-convert` は複数のフェンスを順に処理する。
- `wiki/links` / `wiki/outline` / `wiki/transclude` を v2 manifest 付きの built-in Provider として実装する。`connect` は version 3 offer に全 manifest を含め、承認された `provider_id` を保存する。`serve --node` は `provide_patterns` に一致する manifest を再登録し、`pending` をバックオフ付きで再確認し、承認済みの `(provider_id, manifest_digest)` を1本の `/provider/v2/connect` WebSocket で多重化 attach する。ノード・購読・provider loop は共有の `RefreshGate` で資格情報を更新する。manifest は `reads: ["wiki"]`、`max_concurrency: 8` で、`default_timeout_ms` は持たない。入力は明示 `id` と `wiki/links` の `include`（`outgoing` / `backlinks` / `two_hop`、省略時は全部）・`limit`（1〜200、省略時50）、`wiki/transclude` の `depth`（1〜3、省略時1）で、Content スナップショットを押し込まない。全3種は manifest schema で入力を厳格検証し、未知キー・型不一致・範囲外を拒否する。`wiki/links` は要求セクションを `data` と Markdown 表示で返し、上限で切れたセクションは `truncated: true` として全体を `partial: true` にする。並び順は時刻に依存しない（outgoing は対象キー順、backlinks はタイトル→ID 順、two_hop は重み降順→via キー→対象タイトル→対象キー順）。計算は `crates/wiki-core` の読み取り専用 `query_links` を使い、Content スナップショットを要求しない。
- OAuth の統合接続、refresh token のローテーション、`<node>/credentials.json`（0600）への保存。`serve --node` はノードのスナップショットを使い、`save` は本文が変わっていないときだけ通す。
- 検索は `serve --node` のノードバックエンドで標準の Search API を使う。`fields` はタイトル・別名・タグ・形式・言語・本文、`filter` は `kind=wiki`（2026-12-18、C-10）。
- `list` の `Summary` に `outgoing_count` / `backlinks_count`（`Option`。`list` だけが `Some`、`workspace` 等の他の payload では省略）。`list` は1パスで非 embed リンクを解決し、送信元ごとに重複排除した outgoing と解決先ごとの incoming を集計する（タイトル・別名リンクも解決し、自分自身へのリンクは incoming に数えない）。
- `Summary` に `thumbnail`（ページが最初に埋め込む attachment の Content ID、`Option`）を追加した。`list` と `workspace` の payload が返し、GUI のホーム/リンクのカードは実画像を高さ128px・`contain` で表示する（未取得のときだけプレースホルダ）。`PageInfo` にも `attributes` を追加し、`workspace` RPC が Content の属性を返すようにした（GUI の `Ctrl+I` は `user.*` だけを read-only 表示する）。`model::excerpt()` は見出し・フェンスを除いた複数行を160文字まで連結して返す（80文字のハードカットと末尾「…」は廃止。パレット検索結果行のみ GUI 表示側で72文字に切り詰める）。2026-12-24: `Content.created_at`（UTCマイクロ秒、旧データは0）を追加して新規作成・snippet 作成で設定し、`PageInfo.created_at` / `updated_at` を返す。`PageInfo.created` / `updated` は旧クライアント用に維持。`workspace_info_carries_the_page_attributes` で両 timestamp の伝播を検証する。
- `Content` と `Summary` に `attributes`（`namespace` / `key` / `value`、値は任意 JSON、未知フィールドは保持、空なら省略）を追加した。`attachment_put` は `name` / `media_type` / base64 の `data` を受け取り、node の `original-prepare` で画像原本を登録し、node 発行の Create descriptor を `save` して Content を作る。同一 hash でも別 Content を作り、寸法は実バイトから導出してクライアント指定の `width` / `height` を無視する（属性 `attachment.hash` / `binding` / `name` / `media_type` / `size`、PNG/GIF/JPEG/WebP は `width` / `height`、上限 10 MiB）。`attachment_get` は `attachment.hash` の有無で判定し、node の `original-open` で取得したバイトの SHA-256 と `attachment.binding` を検証して base64 で返す。node は `image/*` 以外の `attachment_put` を 415 で拒否する。node の I/O・hash・base64 は state mutex の外で行い、ロック内は Content の読み書きのみ。
- `attachment_gc` RPC と CLI `wiki-server attachment_gc` を追加した。Content の `attachment.hash` 参照を走査し、node 所有の原本は削除せず参照集合と `backend: "node"` を返す（App API に原本削除がない）。
- node backend は `content_from_view` で非 wiki attributes と extra を保持し、`create_fields` で非 wiki を含む全 attributes を送信する。添付 Content の `kind`/`attachment.*` 属性も写像し、`attachment_get` は node の原本を取得して hash/binding を検証する。`attachment_gc` は node の原本を削除せず、参照集合と `backend: "node"` を返す（App API に原本削除がない）。
- 90 テストが通る（2026-12-22）。
- 既存4ソースの一回限りの移行は [`apps/notes-import`](../../../apps/notes-import) で完了した（W-1b）。停止した `main` へ1030ページ・106画像を取り込んだ。
- 制約:
  - 取り込みの1ページあたり展開量（文字数・件数）の上限は未実装。深さと循環だけを検査する。
  - ホストと snippet の保存は1回にならない（W-10、C-8）。
  - アプリからの kind / 削除競合の解決はできない（所有者・管理のみ）。
  - node backend の実書き込みはコード上は動くが、実ノードでの回帰テストが無い。
  - `list`/`open` の初期状態は起動時スナップショットだが、変更追従は subscribe/resume の専用ポンプが node 購読を写像し、再接続・reset・切断を server の reset_required に変換する。`watch` は互換のため残す。
  - 添付の node backend は画像（`image/*`）のみ `attachment_put` できる（`original-prepare` の制約）。`attachment_gc` は node 所有の原本を削除できないため何も削除せず参照集合を返す。node の I/O・hash・base64 は state mutex の外で行う（lock 内は Content の読み書きのみ）。ソケット行上限 16 MiB は1リクエストのメモリに影響する。

### `apps/wiki-lsp` と `apps/wiki/nvim`

- stdio LSP。`wiki://<id>` の仮想文書、Content-Length framing、diagnostics / definition / references / completion / hover。サーバが無くてもローカルの診断だけ返す。
- Neovim は `:WikiOpen` / `:WikiNew` / `:WikiSave` / `:WikiList` / `:WikiSearch` / `:WikiWorkspace` / `:WikiTitle` / `:WikiTags` / `:WikiDelete` / `:WikiLspStart` / `:WikiGoTo` / `:WikiConflict` / `:WikiResolve`。`BufWriteCmd`、1.5秒のデバウンス自動保存、swap file からの復旧、LSP の自動起動。headless テストがある。
- 書き込み経路と資格情報は持たない（LSP）。

## 3. Desktop GUI

この節は Folio シェル（2026-12-24 から既定）と、`--line-look-proof` の編集面実証、外部 Neovim 連携を記す。旧シェルは 2026-12-24 に削除した。Folio は W-11・W-12 を実装済み（W-12 の共有 Undo を除く）。設計は [design.md](design.md)（骨格・体験・視覚言語）、Elyx モックとの比較結果は [記録](../../records/2026-12-22-folio-desktop-elyx-comparison.md)。旧 v5 モックアップは置き換え済み。

Linux の配布物は `folio-desktop` パッケージ（バイナリは `folio-desktop`、互換のため `wiki-gui` も同梱）で、desktop ファイル `folio-desktop.desktop` とアイコンを `share/applications` / `share/icons/hicolor/scalable/apps` に同梱する。`harmion-update` がこれらを `~/.local/share` へ自動配置する。

`flake.nix` の devShell は `LD_LIBRARY_PATH` に wayland を含み（7d0ab36）、ネイティブ Wayland での起動を確認した。

### Folio シェル（既定）

Folio シェルは `apps/wiki-gui/src/folio.rs` にあり、フラグなしで起動する。旧シェル選択用の互換フラグは 2026-12-24 に削除した。実装済み:

- 常設クロームなし。本文は最大 800px の中央カラム、上端 42px（うち上に 2px の余白）をタブ用に予約する。タブが1枚のときはタブ・`+`・戻る/進むを描かず、上端にポインタが乗ったときだけ戻る/進むを出す。タブは高さ 36px・最小 100px・最大 180px、タイトル 13px SemiBold、非アクティブの `×` はホバー時のみ。タブ内部は左右両端揃えで、タイトルは左12px、28px の閉じるボタンは右10pxに固定する。戻る/進む/`+` は 36×36px で、`+` はタブ列の直後に置く。アイコンは Lucide（同梱 `assets/lucide.ttf` の専用フォントグリフを `icons.rs` に集約、Folio とパレットで使う28グリフ。SVG ではない）。
- 複数タブ、タブごとの戻る/進む履歴、タブの切り替えと終了。スナップショットではなく、保存済みセッションがあれば復元する。履歴先が別タブに開いている場合も元タブの `history_index` を更新する。
- `ContentId` ごとの `DocumentBuffer`（本文・エディタ・版・保存状態）と、文書ごとに分離したエディタと undo。非アクティブのタブはエディタをマウントしたまま隠す。
- W-12（マージ 9fd1870・コミット a09ac70）で、プロセス共有の `FolioCore`（source・summaries・status・titles・buffers・embed_revs・frecency・today/clock・interpreter_reruns・prefetch_pass・`closed_tabs`・全ウィンドウの tabs/active レジストリ・releasing）と、ウィンドウごとの `FolioState`（tabs/active・chooser/palette/calendar/info/delete/lightbox・home_sort・focus/last_editor_focus/pending_fragment・root/status_dot/add_button・エラー signal・pending_windows）に分けた。`FolioState` は `Rc<FolioCore>` を `Deref` し、`FolioState::new_window_state(core)` が独立したウィンドウを作る。
- `DocumentBuffer` は本文の `text` Signal・rev/dirty/save/conflict・links/outline/info・embed 解決キャッシュ・embed_views だけを持ち、本文エディタのハンドルは `BufferView { editor, host, cells }` として view_id（タブごと）で `views` に保持する。最初のビューは primary として既存の `buffer.host/editor/cells` を維持し、2つ目以降のウィンドウは別ハンドルを使う。埋め込み出現のパスは `{owner}@{view_id}/...`、fold はタブ固有 Signal、埋め込み折りたたみは widget ローカル。`redecorate_all` / `in_preedit` / `clear_history` は全ビューを走査する。
- 複数ウィンドウ: `Shift`＋クリック（`LinkGesture::NewWindow`）で `open_window` を呼び新ウィンドウを開く。新ウィンドウは独立したタブ・履歴・モーダル・フォーカスを持ち、`DocumentBuffer` は共有する。未解決リンクは新ウィンドウで作成し、同名候補は chooser の gesture と heading fragment を維持する。埋め込み・フォーカス・見出しジャンプ・添付挿入はそのウィンドウの `BufferView` を使う。`open_with_gesture_fragment` が Current と NewWindow の両方で `#fragment` を適用し、新ウィンドウは `pending_fragment` に設定してレイアウト／エディタのマウント後に見出しへジャンプする（同名候補を選んだ後も適用する）。
- 閉じたタブ履歴: `ClosedTab { id, title, kind, window_id }` を core 共有の `closed_tabs` に保持し、`SessionFile.closed_tabs` に上限50件で永続化する。`SessionWindow` は安定した `id: u64` を持ち、`SessionClosedTab` / `ClosedTab` の `window_id: Option<u64>` とともに永続化する。`Ctrl+Shift+T` は元のウィンドウがまだ開いていればそのウィンドウのタブとして復元してフォーカスし（別ウィンドウならそのウィンドウの tabs/active signal を更新）、元のウィンドウが存在しなければ同じ `window_id` で新しいウィンドウを作って復元する。古いキャッシュの `window_id` なしエントリは現在のウィンドウに戻す。
- 起動時復元: `SessionFile` に `windows: Vec<SessionWindow>` を追加し、旧 `tabs`/`active` も後方互換で読む。最初のウィンドウは同期復元、残りは layout 内で `open_window` して復元する。`closed_tabs` も復元する。snapshot モードは従来どおりセッションを無視する。最後のウィンドウを閉じるときはそのウィンドウのタブを `SessionFile` のフォールバックとして保存する。旧シェルは 2026-12-24 に削除した。`SessionFile` の旧 `tabs`/`active` は後方互換で読む。
- ウィンドウの close: `on_close_request` → `close_window`。ウィンドウは閉じる順序を問わず独立して閉じられ、最後のウィンドウを閉じるとアプリが終了する。非最後のウィンドウは自分のタブと到達可能な埋め込みだけを flush し、他ウィンドウの保存失敗で閉じられない。最後のウィンドウは全 buffer を flush する。そのウィンドウのタブを `closed_tabs` に記録し、view ハンドルを破棄して core から登録解除し、到達不能なバッファを解放してセッションを保存する。任意のウィンドウを閉じられるよう `anti-webui-app` 0.1.0 を `third_party/anti-webui-app` に vendoring し、workspace の `[patch."https://github.com/bea4dev/AntiWebUI"]` で差し替えた（変更は runner のウィンドウ終了処理のみ。最初のウィンドウの終了で全ウィンドウを閉じる特別扱いを削除し、最後のウィンドウが閉じたときにスレッドを終える。`Command::Close` も通常のウィンドウとして閉じる）。
- バッファ解放の到達可能性は `FolioCore` の全ウィンドウの tabs から判定する。ウィンドウ／タブを閉じるとその view_id のハンドルと `@{view_id}/` の埋め込みビューだけを破棄し、他ウィンドウが参照する `DocumentBuffer` は残す。削除は全ウィンドウのタブ・履歴・`closed_tabs`・view に波及する。`discard_view` は全 buffer の views/embed_views から `@{view_id}/` を除去し、`all_view_handles` は `views` に登録中のものだけを返す。`document_row` のタブ不在フォールバックは view を登録しない。旧シェルは 2026-12-24 に削除した。`SessionFile` の旧 `tabs`/`active` は後方互換で読む。
- `WikiSource` 境界（`apps/wiki-gui/src/source.rs`）経由の読込・検索・保存。800ms のデバウンス自動保存、失敗時の dirty 維持とバックオフ再試行、切り替え・タブ終了をまたいだ dirty / `save_error` の保持。ウィンドウ終了時は `on_close_request` で dirty な文書を保存し、失敗したら閉じない。
- 保存の再試行は RPC をやり直すため、通信断のあとも再接続して保存できる。読み込みに失敗した文書は、そのタブへ戻る操作と一覧の更新（refresh）で再試行する。
- 外部更新・競合リロードのクリーン install は `EditorData::clear_history` を直接呼んで Undo 履歴をクリアする。`Ctrl+R` の `refresh_summaries` は rev が異なる clean・非 preedit・非 conflict の開きタブ本文を workspace から install する（dirty は保持し、rev 一致時は余分な RPC を呼ばない）。保存成功時は `replace_summary`（counts 保持）し、`FakeSource` も save/update_title で summaries を更新する。`flush_all` は全 buffers を対象にし、pin された dirty／競合も保存して失敗で close を prevent する（clean な conflicted は従来どおり閉じられる）。
- `save_active` / `close_tab` / `flush_all` は未確定の `title_draft` を commit してから flush する。タイトル入力欄は外側に固定し、`title_error` だけ `dyn_view` に分離してエラー変化でフォーカスを維持する。本文とタイトルが同時に競合したときは body save 前に fields を捕捉し、Title が含まれるなら下書きが committed と同じ値でも `update_title` する。
- タブ切り替え（キーボード／クリック）と新規ページ作成（`Ctrl+N`・`+`）では、行のマウント後にアクティブな文書のエディタへフォーカスを移す。隠れているエディタはキーボードフォーカスを持たない。`last_editor_focus` を保持し、モーダル終了時は最後の editor（埋め込み出現を含む）へ復帰する。ルート `handle_key` のモーダル分岐では、フォーカスが外れていても表面へ戻す。`new_page` は `rebuild_titles` と全 buffer の `redecorate_all` を行う。
- 短い日本語のエラー文言（詳細は stderr）。接続状態は右上の点（通常 `hairline-strong`、失敗時は赤）。エラーは文書の保存・一覧更新・新規作成で別の表示経路を持つ。
- 本文は `text_editor` の `LineLook` で wiki 記法を decorate する。フォーカス行では記号を `text-faint` で出し、他の行では隠す。表はセルをその場で編集でき、Enter とフォーカス喪失で確定する。確定はセル範囲を検証し、表セル内の `|` と末尾の `\` を escape する。再構築後はフォーカスを戻すが、カーソル位置は 0 に戻る（既知の制限）。
- 本文の選択中に `*`・バッククォート・`~`・`[`・`(` を入力すると、選択を `*sel*`・インラインコード・`~sel~`・`[sel]`・`(sel)` で囲む（auto-surround）。`Ctrl+B` は太字。囲んだあとも選択は中身のまま維持され、同じ記号をもう一度入力すると外側へ重ねて囲む（`[` を2回で `[[sel]]`、`*` を2回で `**sel**`）。右へカーソルを動かせば `[選択]()` のように続けて入力できる。1回の undo で戻る。日本語など複数バイト文字でも同じ。選択が無いときはそのまま文字を入力し（`[`/`(` は自動ペア）、表セルのキー入力では発動しない。新シェルと `--line-look-proof` の共有 `editor_view` で動く。
- 本文タイポグラフィは上余白 56px（タイトル y≈100）、本文 15px・行高 1.75、見出し h1=24 / h2=19 / h3=16。タイトル入力欄は 30px を維持する。表は角丸 10px でクリップし、外枠 1px `hairline`、列間の縦罫線 1px `hairline`、ヘッダ行のみ `surface-raised` 面＋SemiBold、本文行は面を持たない（背景色なし）。セルは 13px `text-muted`（フォーカス中は `text`）。解決済みリンクは `accent`・下線なし、未作成リンクは `missing` 色＋破線下線（vendored `anti-webui-core` の `LineLook::dashed`。論理 2px on / 3px off、文字色の 65%、太さは通常の下線の半分で最低 1px）。
- 箇条書きガター・折りたたみ・タスクリスト・インデントガイド（[記録](../../records/2026-12-22-folio-desktop-list-controls.md)）。Android の `ListControls.kt` / `Outliner.kt` / `EditorTextRun.kt` のロジックを `crates/wiki-core/src/list_controls.rs` に移植した。非アクティブ行では箇条書きを 18px 枠内の 5px ドット、タスクを 16px チェックボックス（未完了は枠、完了は `accent` 面＋チェック＋本文取り消し線）で `LineLook` の Widget として描き、カーソル行はソース記号を淡色のまま出す。チェックボックス／シェブロンのクリックで編集・fold（1回の undo、キャレット保持）、`Ctrl+Enter` でもキャレット行のタスクを切り替える。fold シェブロンは左ガターのゼロ幅 inline Widget（負マージン、本文をずらさない）で、アクティブ行でも表示・クリックできる。隠れた行は `Row::Block` の高さ0で折りたたみ、折りたたみ行の末尾に隠れている子項目数付きの「 … N」を非編集ウィジェットで出す。キャレットが隠れた行へ入ると `reveal_folds` で展開し、折りたたみで選択が隠れるならキャレットを親行頭へ移す。`↑`/`↓` は隠れ行をスキップする（PageUp/PageDown は未対応）。インデントガイドは実線 2px・破線 3px on/6px off、行高は本文フォント（15px×1.75=26.25）から導出し隣接行で連続する。x は親マーカーの5pxドット中心に合わせ（`anchor = indent_bytes-1` を2バイト=1レベルとして `depth = anchor/2`、`x = depth*33 + 9`）、実線・破線とも同じ列に載せる。インデントガイド線のクリックは `indent_guides_with_owners` の `owner_start` が指す親項目を折りたたみ、保護ブロックを跨ぐ親では no-op とする。判定は背景画像と同じ `guide_x(anchor)` と行の左端から行い、折り返し行の2行目以降・アクティブ行の raw prefix でもずれず、シェブロン／チェックボックスを押した場合はそちらを優先し、リンク遷移やテキスト選択を起こさない。隠れたキャレットは可視の親行頭へ移す。fold 位置は編集でずれたとき `TextEdit(start/old_end/new_end)` で写像してから `retain_folds` する（折りたたみ行より上の編集に追従）。fold は `FolioTab` ごとの Signal（タブの ViewState、Undo 対象外・永続化なし、タブ遷移でリセット）。Code/Table/Embed 内の行にはガイド／シェブロンを出さず、そのブロックを跨ぐ fold を拒否する。IME preedit 抑制は維持する。`Tab` / `Shift+Tab` は選択行と子孫をまとめてインデントし、`Alt+↑/↓` でサブツリーを兄弟内で移動する。`Ctrl+.` / `Ctrl+Shift+.` で現在行（子がなければ直近の親）の折りたたみ／全折りたたみ・全展開を切り替え、`Ctrl+Shift+L` で箇条書きとタスクを3状態で周期的に切り替える。
- 閉じたコードフェンスは、カーソルと選択が外にあるとき1つのブロックとして描く。言語ラベル（空なら `text`）、行番号、等幅の本文を持ち、コピーアイコンは常時表示する。コピーはフェンスを含まない本文だけをクリップボードへ入れる。本文は `syntax.rs` の独立した `SyntaxPalette` と直接 `tree-sitter` を使う単一パイプラインで着色する。組み込み16言語（rust / c / cpp / python / javascript / typescript / tsx / json / toml / yaml / markdown / html / css / bash / go / nix）と `tree-sitter-ledger` の ledger / hledger に対応し、ブロック全体をパースするため複数行コメント・複数行文字列も正しく着色する。結果は単一の `(言語, 本文ハッシュ)` キャッシュ（上限512件）に保持し、capture 名は `SyntaxPalette` のトークンへ直接マップする（`CodeTheme` 変換層なし）。文法・クエリの injection は必要な言語だけワーカースレッドで遅延コンパイルし、初回はプレーンに見え、ready 後にプレビューと編集面を再装飾する。背景は `code-bg`、全トークンは AA 4.5:1 以上。`fn` を `text-muted` にする旧規則は廃止。未知言語・空言語・64KB 超はプレーン。クリックするとブロックの先頭にカーソルを置いて元のフェンス付きのソース編集に入り、カーソルまたは選択が中にある間は等幅のソース行を編集する。編集中の行も `LineLook` の marks で同じ色を当てる。閉じていないフェンスはソースのまま。新シェルと `--line-look-proof` の共有 `editor_view` で動く。
- IME preedit 中は再解析と再装飾を止める。各 `editor_view` が直前の decorate 済み Row 列を保持し、preedit 中は `decorate_rows` がキャッシュを返す。preedit が終わると再解析・再装飾する。フォーカス中の Edit/Editor の preedit を共通判定（`focused_editor_in_preedit`）し、本文・埋め込み・表セル・タイトル・パレットの変換中はシェルのショートカットと Escape（埋め込みからの戻りを含む）を抑止する。preedit 中の外部更新・reload は workspace の写しを `pending_workspace` に保留し、50ms の settle タイマーで preedit 終了を待ってから install する。install 時は dirty／`save_generation` を確認し、保留中の編集があれば破棄する（上書きしない）。`on_buffer_change` で `pending_workspace` を無効化する。
- 表・コード・埋め込み・Interpreter・`!{{ }}` の合成ブロックは本文 800px カラム内に収める（ブレイクアウト廃止）。ブレイクアウトを維持するのは幅広画像だけで、intrinsic width が 800px を超えるとき `breakout = min(80, max(0, (幅-800)/2 - 24))` の範囲で左右へ広げ、狭い窓では縮小する。
- カーソルと選択が外にあるとき、`![[...]]`・閉じた `!` フェンス・解釈の埋め込みは1つのブロックとして描く。`!{{ query }}` の合成ブロックはページ埋め込みと同じ Variant 1（背景なし・左 `[` ブラケット・キャップ折りたたみ・Lucide）で、一致項目を ID 順にページ埋め込みの読み取り専用プレビューとして並べる。項目は開けるがその場では編集しない（元ページで編集）。0件は「該当なし」、構文エラーは「条件が不正です」、項目の本文読み込み失敗は「読み込めません」、上限（100件）超過は「他 N 件」、深さ4以上は「深すぎる」を静かに出す。カーソルまたは選択が条件行にある間は元の `!{{ ... }}` をソース編集する。
- カーソルと選択が外にあるとき、`![[...]]`・閉じた `!` フェンス・解釈の埋め込みは1つのブロックとして描く（`!{{ query }}` は上の Variant 1 の項）。上キャップに折りたたみの矢印・タイトル・snippet の言語ラベル・ページで開く・`⋯` を置き、本文は `code-bg` の面（角丸 10px）、下端は本文コンテナ自身の下端 1px `hairline-strong` ボーダーに統合し角丸 10px に沿って閉じる（入れ子でも空帯を作らない。snippet は下端線なしを維持）。折りたたむとタイトル行だけを残し、上キャップの下2隅も角丸10pxにして4隅を揃える（展開時のキャップは上2隅のみ）。深さ3も折りたたみシェブロンで畳める。折りたたみは即時（アニメーションなし）。カーソルまたは選択が中にある間は元のソース行を編集する。コードブロック・表・埋め込み（キャップ/本文）・Interpreter の角丸は 10px に統一する。未解決の非 Interpreter 埋め込みはコンパクトな1行バーのため 8px（§5.3）。解決済み埋め込みの `⋯` は「ページで開く」「リンク解除」の2項目（2026-12-24 に「編集」を廃止。Interpreter は「参照をコピー」を維持したまま「リンク解除」を追加）。未解決の非 Interpreter 埋め込みの既存メニューにも「リンク解除」を追加する。
- snippet の埋め込み（`!` フェンス、または snippet の `![[id]]` 取り込み）はキャップ高さ 30・`code-bg` の本文・タイトルなし・言語ラベル（`text-muted`、等幅 11px）・右にコピーと `⋯`（開くボタンなし）で、下端の閉じ線を出さない。本文は行番号付きで、プレビューは複数桁対応の右揃え、編集時は gutter を出す。本文は `content.language` を言語として `SyntaxPalette` で着色し、読み取り専用プレビューと `EditorOptions.code_language` を使うその場編集の両方に効く（`!` フェンスと `![[id]]` の両方）。
- 編集可能な埋め込み（表セルを含む子孫）にフォーカスすると、上キャップの背景を `accent-quiet` にするだけにする（枠・`Esc` チップ・完了チェックは廃止）。本文クリックで編集を始め、`Esc` でホストへ戻る。メニューは「ページで開く」「リンク解除」の2項目。
- 埋め込みの上キャップ `⋯` の「リンク解除」は、Android（[android-design.md](android-design.md) §10）と同じ単純解除にする（[記録](../../records/2026-12-22-folio-desktop-unlink.md)）。ページ埋め込み（`![[id]]`）は行頭の空白を保ち最初の `!` だけを外して `[[...]]` に戻す（target/label/fragment を保持）。`!` フェンス、snippet の `![[id]]`、`!{{ }}` クエリ、Interpreter はその行（複数行フェンスはブロック全体）を改行ごと削除し、前後に余分な空行を残さない。範囲は `wiki-core::embed_removal_range`（ページ埋め込みは GUI 側で `!` を1文字外す）で求め、その編集欄の `EditorRef::replace` で1回の undo 可能な編集にする。ホスト本文は dirty になり通常の自動保存に乗る。ネスト埋め込みは編集対象バッファを編集しホストは不変。解除後は既存 prefetch が `direct_embeds` を更新し未使用バッファを解放する。範囲が変わっていた／見つからない場合は何もしない。解決済み Interpreter は「参照をコピー」を残したまま「リンク解除」を追加、未解決 Interpreter・未接続／エラー行はメニューなしのまま。要件 §5.3 は単純解除の現決定に合わせて更新済みで、2択確認ダイアログ（本文を残して独立した Content にするか、参照だけを外すか）は将来の検討とする。Android 実装が `!` 外し／行削除のみであり、独立 Content の作成・本文参照置換の意味論が未決のため。
- 未解決の非 Interpreter 埋め込みは、キャップなし36pxの1行（`surface` 角丸8、左12/右8px）に `LINK_OFF` アイコンと対象名（13px `text-muted`）だけを置き、右端に28pxの `⋯` を置く。警告色・警告アイコン・開くアイコン・枠線は使わない。メニューは「参照をコピー」と解除可能なら「リンク解除」。深さ4以上は控えめなアイコン付きの通常のリンクへフォールバックする（クリックで開ける）。Interpreter の未解決/未接続は別系統で従来どおり。
- 深さ1–2のページ埋め込みと snippet 埋め込みは、本文を参照先 `ContentId` の `DocumentBuffer` に直接バインドしてその場で編集する。ホストの本文は dirty にならず、タブと埋め込みは同じ `DocumentBuffer` を共有する。上キャップの折りたたみ・ページで開く・メニューは維持し、`Esc` で親エディタへ戻る。保存に失敗した埋め込み先は埋め込み内に「保存できません」、競合は埋め込み内に既存の通知文言と「読み直す」「この端末の下書きで上書き」を出す。終了時と `Ctrl+S` はタブから到達可能な編集可能な埋め込み先も flush する。
- フラグメント付き埋め込みは編集不可の読み取り専用、自己・循環埋め込みも編集不可。バッファはタブからの到達可能性で解放し、循環していても参照が0になれば解放する。前読み（prefetch）は深さと予算をツリー全体で共有する。
- 埋め込み先は `WikiSource` から深さ3まで前読みした `ContentId` ごとのキャッシュを resolver が読む。ホストの本文は書き換えず、decorate は RPC を呼ばない。参照先の版が変わると（外部更新・アプリ内保存）再解決し、削除された参照先を除く。一覧の refresh でタイトルだけの参照先も再解決する。深さ3・フラグメント・循環のプレビューは同じバッファの編集を即時反映する。1回の前読みで読む件数は `MAX_PREFETCH_FETCHES` で抑える。埋め込み出現のキャッシュキーは `block.start` ではなく `ordinal:embed_cache_key` を使い、無効な `EmbedView` を剪定する。埋め込み先の一時読込失敗は rev=None でキャッシュし、status 復帰／refresh で再試行する。`prefetch_one` の clone は借用にした（summaries Vec の clone は残る）。
- Interpreter（`![provider(args)]`）は埋め込みと同系統の静かな枠で描く。上キャップに provider 名と種別（登録名を最後の `/` で分割、スラッシュなしは名前のみ）、本体に `displays[]`（空なら `data` JSON）、操作は再実行とメニュー（既存の「参照をコピー」）、下端は本文コンテナ下端の 1px `hairline-strong` ボーダー、本体は角丸 10px。通常の結果表示は上キャップ左端のシェブロンで本文を折りたためる（折りたたみ時は下2隅も角丸10px、再実行とメニューは残す。2026-12-24）。成功キャップは `partial` なら小さく「一部」を出す。`text/plain` は等幅 12.5px、`text/markdown` は安全なインライン描画、base64 の PNG/JPEG/WebP は `alt` 付きでインライン表示し、許可外 media type はノードが 502 で拒否、クライアントは壊れた画像や解釈できない display を静かなフォールバック行にする。エラー・未接続・mismatch・キャンセルは危険色を使わず静かな1行で、未接続は「未接続」、mismatch は「定義が更新されました / 再実行してください」、キャンセルは「キャンセルしました」、引数不正は「引数が不正です」、その他のエラーは日本語見出しに code と message を控えめに添える（詳細は stderr）。実行中は「実行中」とキャンセル操作を出し、worker が `interpreter-cancel` を別接続で送る。args は `EmbedRef` に保持し、`source::parse_interpreter_args` が空・JSON オブジェクト・`key: value` 列（`[]`/`{}`/文字列内カンマを保護し、JSON リテラルと裸識別子を許す）を厳格に解釈する。パース結果に `id` が無いときだけ埋め込み先 ID を補い、明示 `id` は上書きしない。構文不正は RPC を送らず、接続状態を失敗にせず静かな `invalid_input` 行（再実行のみ）を出す。prefetch/effect は `wiki-server` の Interpreter v2 橋渡し（list/describe/watch/call/cancel）を呼び、decorate はキャッシュを読むだけ。呼び出しは `provider_id` と `manifest_digest` をピン留めし、409 `interpreter_mismatch` では説明を再取得して状態表示し、次の再実行で新 digest を使う。一覧はバックグラウンドの `interpreter-list` + 20秒 `interpreter-watch` で追従する。`wiki-server` が 501 を返す非 node 構成では旧 `provider_call` にフォールバックし、その際も `name` を除くパース済み `input` オブジェクト全体を透過する。fingerprint は手動再実行 nonce・保存済み rev・一覧の全 (id, rev) とアプリ内の版から計算し、入力中の未保存下書きでは再呼びしない。保存確定・一覧 refresh・他ページの更新／削除・手動再実行（`no_cache: true`）で再解決する。再実行カウンタは buffer 解放／タブ終了で掃除する。`Unresolved` の間は provider 分割表示と「参照不可」の専用プレースホルダ（メニュー・再実行なし）。深さ4以上はクリック不可のプレーンテキスト（`LINK_OFF` アイコンと `provider(args)`）。エラー・未接続では接続状態を失敗にせず、成功／エラー時に status signal を同期する。`refresh_buffer_meta` の失敗時も status を同期する。
- 本文の描画済みリンクは、通常クリックで現在のタブに開く。`Ctrl`/`Cmd`＋クリックは同じウィンドウの裏タブに開き、フォーカスを奪わない。`[[id:...]]` は id（フラグメントを除く）、`[[title]]`・`[[title|label]]` はタイトルまたは別名で解決し、ページだけを対象にする。リンク装飾用の titles もページのみを対象にし、snippet/attachment を既知扱いしない。未解決のタイトルリンクはページを作成して開く。作成に失敗したらホスト本文を変えず「リンク先を作成できません」と出す。`Shift`＋クリック（NewWindow 保留）は未作成ページを作らず chooser も起こさない無副作用の return にする。
- 同名のリンク先は、抜粋だけを出す選択オーバーレイを開く。ダイアログは 560px・padding 20・gap 16、ヘッダ「同名のページがあります」と閉じるボタン、ページ名 19px SemiBold、候補カードは radius 8 / padding 12、選択行は枠線なしで `surface-hover`、非選択は `surface`、非選択 hover は `surface-raised`（パネル `elevated` とは別の明度）、本文は3行プレビュー（snippet/code は等幅 12px、ページ散文は IBM Plex Sans JP 12px、空ページは「（空のページ）」）。候補行はページ名を出さず本文の先頭で見分け、並びは作成が古い順（同時刻は Content ID 昇順、D-58）。行のクリック／`Enter` で開く。footer のチェックボックス1つ「今後もこのページを開く」を `Space`／クリックで切り替え、開くたびにリセットする。チェック付きで開くと、クリックした本文リンクを `[[id:<hex>|<label>]]` に正規化する（見出しフラグメントは `id:<hex>#fragment` に保持し、ラベルは元の表示名を維持、空ラベル `[[Dup|]]` も対応）。1回の undo で戻り、dirty になって自動保存に乗る。範囲がずれている・char 境界外・既に `id:`・コード／埋め込みブロック内では何もしない。`LinkActivation` は `source_id` とクリック元のエディタを持ち、埋め込み先のエディタからのリンクも正しいバッファ／エディタを編集する。コード／埋め込み内のリンクはクリックしても chooser を開かない。パネル余白クリックで閉じず、chooser は全キーを `prevent_default` する。`↑`/`↓`/`Enter`/`Esc` とスクリムで操作でき、キーボードを閉じ込め、閉じるとエディタへフォーカスを戻す。
- `Ctrl+I` は常設クロームを持たない 520px のメタ情報・プロパティのモーダルをトグルする（design §4・requirements §8.1）。上部にタイトルと閉じるボタン、本文に `user.*` のみを「プロパティ」として read-only の素の行で表示し（キーは等幅、値は箱なしのテキスト）、フッターにテキストのみの「更新 YYYY-MM-DD HH:MM」「作成 YYYY-MM-DD HH:MM」と右下に「ページを削除」を置く。日時は `PageInfo.created_at`/`updated_at`（UTCマイクロ秒）を `harmion.timezone` のローカル時刻の分までに統一し、0の旧サーバでは `created`/`updated` 文字列にフォールバックする。語数・タグ・別名・種類の行は出さない（種類の内部値 `page` 等も出さない）。`PageInfo.attributes` は workspace RPC の追加で取得する。`user.*` の編集・追加・削除は未実装。ポップアップは上端から 180px の位置に置く。`Esc`・スクリム／外クリックで閉じ、フォーカスをエディタへ戻す。モーダル中は全キーを `prevent_default` して背面の本文・タブ操作へ漏らさない。ホームタブやアクティブページが無いときは開かない。既存の chooser／palette／calendar と優先順位を維持する。
- ページ削除は `Ctrl+I` の情報ポップアップ下部のゴミ箱アイコン＋「ページを削除」から開く 420px のモーダル確認で行う。警告アイコン1つ、「ページを削除」、対象タイトルは素のテキスト、「アプリ内では復元できません」、キャンセル/削除、×を置く。Esc・スクリムで閉じてフォーカスを戻し、背面のキーを遮断する。`WikiSource::delete(id, rev)` を追加し、`LocalSource` は `delete` RPC を呼ぶ。成功時は summaries から除去・titles 再構築・dirty/競合/保存予約の無効化、flush なしでタブ削除、隣タブへ切替、buffer 解放、session 保存、他タブの履歴から削除 id を掃除、全 buffer の redecorate とメタ更新、フォーカス復帰を行う。409 は `current_rev` を採用し、無ければ workspace で rev を再取得して再試行できる（ダイアログは開いたまま「ページが更新されました」）。その他の失敗は「削除できませんでした」をダイアログ内に出す。
- 添付画像（W-5）は、wiki-server の `Content` / `Summary` に `attributes`（`namespace` / `key` / `value`、任意 JSON、未知フィールド保持、空は省略）を追加し、`attachment_put` / `attachment_get` / `attachment_gc` RPC を足した。`attachment_put` は `name` / `media_type` / base64 の `data` を受け取り、node の `original-prepare` で画像原本を登録し、node 発行 descriptor の `save` で `kind` に `attachment` を含む Content（属性 `attachment.hash` / `binding` / `name` / `media_type` / `size`、PNG/GIF/JPEG/WebP の `width` / `height`）を作る。上限は 10 MiB。同一 hash でも別 Content を作り、寸法は実バイトから導出してクライアント指定の `width` / `height` を無視する。`attachment_get` は `attachment.hash` の有無で判定し、node の `original-open` で取得したバイトの SHA-256 と `attachment.binding` を検証し base64 で返す。node の `attachment_gc` は原本を削除せず参照集合を返す。ソケットの行上限は 16 MiB（上限付き読み取りで 413、UTF-8 不正は 400）。GUI は `WikiSource::attachment_put` / `attachment_get(id, expected_hash)` を追加し、受信バイトの SHA-256 を検証して不一致はキャッシュせず失敗する。添付キャッシュは `(ContentId, hash)` キーで LRU 上限8件にし、`resolve_embed` で bytes の SHA-256 と `attachment.binding` を検証する。`![[id:<hex>]]` の解決先が `kind` attachment ならキャップ・閉じ線なしのインライン画像（`ImageSource::Bytes`、カラム幅、`aspect_ratio` は属性 `width` / `height` から）として描く。クリックで全画面ライトボックス（スクリム・画像・ファイル名・閉じる、Esc/スクリム/閉じるボタンのみで閉じ、画像・ファイル名クリックでは閉じない、閉じたらフォーカス復帰）。平常時はファイル名非表示、ホバー時のみ画像内側左下にファイル名を出す。原本未到着は高さ48pxの一行（`surface-raised`・角丸10・左右12px）に画像アイコン15px `text-muted`・等幅ファイル名13px `text-muted`・右に「同期待ち」12px `text-faint`・再読み込み28px/15px `text-muted`を置き、再試行できる。pending行から画像へ差し替わったときは `BufferView.scroll` と `FolioState.pending_attachments` で高さ増分をスクロールに補正する（画像上端がビューポート上端より上のときのみ一度）。ファイルのドラッグ＆ドロップで `attachment_put` し、ドロップ位置に `![[id:<hex>]]` を1回の undo 可能な編集で挿入する（行中なら前後に改行を補ってブロック化）。失敗時はトップバーに短いエラー（「10 MiB を超えています」「対応していないファイルです」「ファイルを読み込めません」「添付を保存できません」）を出し、10 MiB 超は metadata で先に判定する。添付は編集バッファ化しない。
- GUI の `WikiSource::attachment_get` は取得失敗を Missing / Unsupported / Unavailable / Rejected に分類して `attachment_failure` に保持し、取得成功で消す。404/400 は欠損、501 は未対応、transport/503 は一時失敗として区別し、JSON-RPC エラーで接続状態をオフラインにしない。`workspace` は添付 Content の原本を先に確認し、恒久的な欠損・未対応は未解決（欠損）として返し、一時失敗は再試行可能なまま返す。成功時は原本をキャッシュして続く `attachment_get` をキャッシュヒットにする。
- タイトルは本文の上に常に表示される編集欄（30px の表示サイズ）。`Enter` またはフォーカス喪失で確定し、`update_meta` を呼ぶ。入力欄は外側に固定し、`title_error` だけ `dyn_view` に分離してエラー変化でフォーカスを維持する。本文の最初の非空行が正確に `# <旧タイトル>` のときは、同じ確定で本文の見出しも書き換え（1回の undo で戻る）、その保存が返した revision でメタデータを更新する。空のタイトルは拒否する。失敗時は前のタイトルと入力中の下書きを残して短いメッセージを出す。revision が競合したら本文と同じ競合の経路に入り、自動保存を止めて項目一覧と下書きの2操作を出す（明示の上書きでタイトルの下書きも確定する）。本文とタイトルが同時に競合したときは body save 前に fields を捕捉し、Title が含まれるなら下書きが committed と同じ値でも `update_title` する。
- 保存・タイトル更新の 409 `revision_conflict` を構造化して検出する（項目と現在の revision。項目は `body` / `title` / `tags` / `aliases` をサーバの語彙のまま取り、未知の項目は捨てる）。競合した Content の自動保存とバックグラウンド保存・終了時保存を止め、下書きと dirty を残す。接続状態は失敗にしない。本文の上に危険色を使わない短い通知を出し、項目一覧（本文・タイトル・タグ・別名）と2操作を置く。「読み直す」はサーバの写しで下書きを置き換える（新しい revision の場合に加え、同一 revision でもサーバ内容が保存済みと異なっていれば install する。同一 revision かつ未変更のときのみ下書きと競合を残して「新しい版が見つかりません」、RPC 失敗なら「読み直せません」）。「この端末の下書きで上書き」はサーバの現在の revision に対してこの端末の下書きを明示的に書く（本文は dirty か本文の競合のときだけ書き、タイトルだけの競合で本文を上書きしない。再び競合したら通知を出し直す。通信失敗では競合と下書きを残す）。競合中の `Ctrl+S` は上書き経路へ回る。フィールド単位のマージや解決 UI は持たず、正となる解決はノードアプリの画面（D-42・C-11）。Linux にはノードアプリの入口が無いため、Folio Desktop からノードアプリの競合画面へ誘導する導線は未実装。
- ホームは `Ctrl+T` の一時タブ（sentinel `folio:home`。既存ならフォーカス、ページを開く／新規作成するとそのタブを上書きし、履歴に残さない。セッション復元ではホームタブをページとして読み込まずに戻す）。6列のカードグリッド（`folio_cards`、220×220、列間16px・行間16px、部分行は左揃え）を中央寄せにし、ヘッダもグリッドの左端に揃える。領域の下に 120px のボトムスペースを置く（日付オーバーレイ回避）。カードは4辺 18px のコンテンツ padding に統一し、タイトルと抜粋を置く。抜粋は残り高さを flex で満たし、実際にオーバーフローしたときだけ下端に高さ 26px のフェード（カード面の色、ホバー時は hover 面。コンテンツ領域の下端＝カード下端-18px に接する）を出す。画像ありカードは「タイトル→全幅の画像帯→抜粋」で、画像帯は基本 128px（左右 padding を負マージンで打ち消し、`surface-raised` の面に `contain` で画像全体を表示する）、抜粋が収まらない分だけ最小 96px まで縮める。`Summary.thumbnail` があれば実画像を表示し、未取得のときだけプレースホルダを出す。抜粋は最初の改行で切らず複数行を連結し、サーバ `model::excerpt()` と GUI `excerpt_of` ともに160文字までに収める（末尾「…」なし。パレット検索結果行のみ表示側で72文字 truncate）。空ページはタイトルのみ、長いタイトルは2行まで。ソートは `surface` のセグメント枠（高さ36、padding 2、gap 2）に 38×32px のアイコンを3つ（更新順・リンクが多い順・孤立ページ、リンク数は `LINK`）。更新順は `Summary.updated_at` 降順（同時刻はサーバ順。保存・作成で再整列）、リンク数はサーバ `list` の `outgoing_count` と `backlinks_count` の合計、孤立は `backlinks_count == 0`。件数が無い旧キャッシュや検索結果は `refs` にフォールバックし、孤立扱いしない。右上に定期ノート（`SCHEDULE`）・新規作成・コマンドパレットの 36×36px アイコンを間隔 8px で置く。
- 本文下にリンク・2-hop 領域。直リンクとバックリンクをフラットに重複排除し、2-hop は via ごとに1行で1列目をタイトル専用のアンカー（`accent-quiet` の面と、カード自身の左 3px `ACCENT` ボーダー。角丸12pxでクリップ）、子は列数-1で折り返し、折り返し行は1列目を空ける。同一グループ内のカード間は縦横とも16px、由来の境界（直リンク・バックリンク群と2-hop群の間、viaが異なる2-hop群同士の間）は32pxのグループ余白を置く。ホームと同じ6列カードグリッドを中央寄せにし、カードは `Summary.thumbnail` があれば実画像を高さ128px・`contain` で表示し、未取得のときだけプレースホルダを出す。領域の下に 120px のボトムスペースを置く。クッション（107px + 1px の HAIRLINE + 40px）と区切り線を置き、リンクが0件なら非表示。カードのクリックは通常=現在のタブ、Ctrl/Cmd=裏タブ、Shift=新ウィンドウ（W-12 で実装済み）。workspace のメタ（links/outline/info）は `DocumentBuffer` にキャッシュし、保存・rename 後は保存したページだけ更新、他のタブは切り替え時または明示の refresh で更新する。2-hop の子の行間で同じページが重複し得る（P2、未修正）。
- コマンドパレットは `Ctrl+K`、680px の中央パネル、全画面スクリム、1本のリストでセクションなし。空入力は Frecency 順（先頭20件）と今日の ISO 日付のデイリー行（`Ctrl+D`）。今日のページが一覧に含まれるときはデイリー行を出さない。入力ありは120msのデバウンスで `WikiSource::search`、完全一致ページはローカル summaries から先頭に固定し、検索失敗・空結果でも開ける。検索結果行の抜粋は一覧性のため表示側で72文字に切り詰めて「…」を付ける。一致箇所は accent。作成行『X』を作る（`Ctrl+Enter`）は完全一致ページが無いときだけ出し、設定・ホーム・Neovim・コピーのコマンド行があっても抑制しない（2026-12-24 に変更）。「設定」は「設定」と検索したときだけコマンドとして表示する。見出しジャンプは `#` または `Ctrl+Shift+O` で現在の本文から outline を解析し、選ぶと `line-1` を `scroll_to_line` する。`#fragment` の見出しスクロールも実装し、新規タブはマウント待ちの `pending_fragment` 経由でスクロールする。キーボードは ↑↓/Enter/Esc/Ctrl+Enter/Ctrl+D、クリック、Ctrl/Cmd+クリックで裏タブ。モーダルは Tab/Enter/Space を抑止して背後の top bar を操作不可にし、閉じるとフォーカスを戻す。frecency はパレットのページ選択・作成・設定と、デイリーを開く経路（`Ctrl+D`・カレンダー・パレットのデイリー行・ホームヘッダ）で記録し、snapshot 時はキャッシュに書かない。ホームのカードや本文リンクからのページ遷移ではまだ記録しない。
- コマンドパレットの「Neovim で開く」: 空入力・ホームタブでは出さず、`neovim` / `nvim` / `neovide` / `ネオビム` / `ネオヴィム`（大小文字区別なし）の完全一致で検索したときだけ、ホームタブ以外のアクティブページがある場合にコマンド行を出す。同じ語の完全一致ページがあってもコマンド行を出し、完全一致ページが無ければ作成行も併せて出す。実行時にアクティブページのタイトル下書きと本文（編集可能な埋め込みを含む）を flush し、成功後に `neovide::Manager` の既存経路で `ContentId` を開いてパレットを閉じる。保存失敗は「保存できません」、起動失敗は「エディタを開けません」をパレット内に出して閉じない。常時ポーリング・双方向フォーカス同期はしない（D-51）。
- コマンドパレットのページコピー2種: ホームタブ以外のアクティブページがあり、`コピー` / `copy` / `展開` / `expand` / `plain` / `markdown` / `md` / `raw` / `そのまま` / `そのままコピー` / `展開して` / `展開してコピー` / `expanded` / `ソース` / `source`（大小文字区別なし）の完全一致で検索したときだけ「そのままコピー」「展開してコピー」を併記する。完全一致ページが無ければ作成行も併せて出す。「そのままコピー」は現在のバッファの Markdown ソースをそのままクリップボードへ入れ、保存しない。「展開してコピー」はサーバの `wiki/transclude`（`depth: 3`）の展開本文を使い、`[[id:<hex>|表示名]]` → 表示名、`[[id:<hex>]]` → 現在のタイトル、`[[タイトル|表示名]]` → 表示名、`[[タイトル]]` → タイトルに直してコピーする。ラベルなしでタイトルが引けない ID は残す。展開は保存済み本文が対象で、RPC 失敗時は「展開できません」を出してパレットを閉じない。
- 左下に「12月21日 (月)」形式の日付を置き、クリックで 340x316/362 のカレンダーを開く（月表示、前月／翌月・今日、5/6週×7、今日の印、既存デイリーのある日の印、←→↑↓/PageUp/PageDown/Enter/Esc、日付クリックでその日のデイリーを開く／作る）。パネルは `elevated`。今日ボタンは `LocateFixed` アイコンの28pxボタン（アクセシビリティラベル「今日に戻る」）で、今月表示中は非表示・別月表示中だけ右上に出す。ヘッダは `‹` / 月ラベル（最小112px・中央寄せ）/ `›` の並び。今日は未選択時に `ACCENT` 文字＋SemiBold＋1px `ACCENT` アウトライン（「今日」の基準点にのみ使う意図的な例外）、選択日は `SURFACE_HOVER` 面＋`TEXT`（Regular）、今日かつ選択中は `SURFACE_HOVER` 面＋`ACCENT` 文字＋SemiBold＋1px `ACCENT` アウトライン（両方維持）。ドットは今日・選択中も含めて「タイトルが ISO 日付と一致するページがある日」だけ `text-faint` 4px で、ノートの有無だけで判定する。選択セルの hover は選択面を保ち、非選択セルだけに `SURFACE_HOVER` の hover を当てる。月移動は対象月1日を選択し、開き直しは今日を選択する。今日セルの数字は 13px（`typeScale.tab`）・行高1.0・ドット間隔3px。週数はその月に必要な5/6行だけを描き、パネル高は316px/362px。日付オーバーレイは閉じている間 `surface` / `text-faint` / `text-muted`、カレンダーを開いている間 `surface-raised` / `accent` / `text` にする。描画順はモーダルより下にし、フォーカス復帰はモーダルスタック対応で一元化する。`Ctrl+D` で今日のデイリーを開く／作る。today は利用時に再計算し、`harmion.timezone` + `harmion.day-start` の次の境界タイマーでも更新する。ローカル時刻は `crates/settings`（`jiff`）の `harmion.timezone` を使う。
- デイリーは `wiki.period=daily` / `wiki.date` / `wiki.template` を書き、`harmion-settings` の `folio.daily-template` が指すテンプレート Content を展開する。テンプレートは `template, wiki` kind の通常ページで、先頭 frontmatter の `user.*` を新規ページへコピーし、本文を `{変数|フィルタ}` で生成時に置換して結果を本文として保存する。変数は `today` / `yesterday` / `tomorrow` / `now` / `title` / `week`（`YYYY-Www`）/ `month`（`YYYY-MM`）/ `year`、フィルタは strftime の `%Y %m %d %H %M %S %j %a %A %b %B` と `%%`、`title` は `slug`。未知の変数は Android と同じく残し、不正な指定子は既定フォーマットへフォールバックする（厳格版 `render_template_checked` は生成を止める）。コードフェンス・インラインコード内は置換せず、`\{` はリテラルの `{`。テンプレート未存在・読み込み失敗・厳格な構文エラー・空結果では `# YYYY-MM-DD\n\n` にフォールバックする。検索・カレンダーのドット・パレット重複判定は `wiki.period` / `wiki.date` を第一優先とし、属性の無い旧 ISO タイトルのページも後方互換で拾う（別日の `wiki.date` を持つページはタイトル一致でも再利用しない）。設定画面は §4.3 のモーダルで、`harmion-settings` のテンプレート・タイムゾーン・開始時刻・ホーム既定を編集する。
- 配色は `apps/wiki-gui/src/folio_theme.rs` に [design.md](design.md) §10.1 の UI 17 トークンと `Theme` の対応を持つ。コード用は UI トークンから派生させない独立した `SyntaxPalette`（`syntax.rs`、18 トークン）を持つ。新シェルにだけ適用する。スクリムは `SCRIM` / `SCRIM_SOFT` / `SCRIM_FAINT` / `SCRIM_POPOVER` / `SCRIM_LIGHTBOX` の定数に統一した。SemiBold は `IBMPlexSansJP-SemiBold.otf` を `WIKI_SANS_SEMIBOLD_FONT` として同梱し、`flake.nix`・`build.rs`・`main.rs` で登録する。アイコンは Lucide（同梱 `assets/lucide.ttf` の専用フォント family を `icons.rs` に集約。SVG ではない。`anti-webui-symbols-outlined` は wiki-gui から削除）。表は角丸10px・外枠1px `hairline`・列間縦罫線1px `hairline`、ヘッダ行のみ `surface-raised` 面＋SemiBold、本文行は背景なし。コード・表・埋め込み・Interpreter の角丸は10px、未解決の非 Interpreter 埋め込みは8px。タスクのチェックボックスは本文との間隔 10px、入れ子リストのインデントはレベルごとに固定 33px、インデントガイドの x は親マーカーのドット中心（2バイト=1レベル、`x = depth*33 + 9`）。

### 実証（`--line-look-proof`）

`apps/wiki-gui/src/editor_proof.rs` と `apps/wiki-gui/src/editor_proof/` 配下のモジュール（`embed/{attachment,body,page,widgets}.rs`、`table.rs`、`interpreter.rs`、`link.rs`）。2026-12-30 の `3b6b312` で埋め込みビューと表を `editor_proof/` に分割した。`text_editor` を直接使い、`wiki-core` の文書・インライン解析から wiki 記法を decorate すること、表のセルを編集できること、コードブロックを表示して編集できることを `--line-look-proof` で確認する。`--snapshot` と組み合わせて PNG を出せる。セル編集は日本語 IME、確定、再構築後のフォーカス、表内の `|` と末尾 `\` の escape のテストがある。コードブロックはブロック表示、ホバー時のコピー、クリックでのソース編集をテストする。

### 旧シェル削除と Folio 既定化（2026-12-24）

- `wiki-gui` はフラグなしで Folio シェルを起動する。旧シェル選択用の互換フラグは 2026-12-24 に削除した。`--line-look-proof` は編集面の実証ハーネスとして維持する。
- 旧シェル専用モジュール（`runtime` / `shell` / `workspace_view` / `sidebar` / `inspector` / `palette` / `shelf` / `outline` / `overlays` / `toolbar` / `state_ops` / `markdown` / `markdown_render` / `text`）と `gui_markdown_tests`、旧シェル用 UI ヘルパー・旧シェル専用アイコン、`app_theme()`、`display()`（Noto Serif CJK JP）を削除した。`#![allow(dead_code)]` は撤去し、必要な箇所だけ局所的に許可する。
- `text::excerpt_of` は `source.rs`、`truncate_chars` は `folio.rs` へ移した。外部 Neovim 連携の `neovide.rs`、LSP、`apps/wiki/nvim` は維持する。`apps/wiki-gui/src/syntax.rs` で直接 `tree-sitter` を使う単一のハイライトパイプライン（`SyntaxPalette`、組み込み16言語の grammar、`tree-sitter-ledger`、`tree-sitter-nix`）を実装し、旧 `highlight.rs` と `anti-webui` の `code` フィーチャー依存を削除した。`anti-webui-markdown` は旧シェルと一緒に依存から外した。
- スナップショットとフラグ: `--snapshot PATH`、`--page TITLE`、`--width N`、`--height N`、`--line-look-proof`、`--licenses`。旧シェル専用の `--search` / `--query` / `--shelf` / `--info` / `--outline` / `--shortcuts` / `--empty` / `--tab` / `--edit` は削除した。
- 検証（2026-12-24、Tree-sitter 単一パイプライン化後）: GUI 359 passed / 1 skipped（1 件は実 Neovide を開く。単一パイプライン化で Nix の単体・UI テストと全言語コンパイルのテスト3本を追加）、server 91 passed（`nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`。合計 450 passed / 1 skipped）。

### 制限（W-11 の残り）

- 既定は Folio シェル。D-52 の複数ウィンドウと `Ctrl+Shift+T` の閉じたタブ履歴は W-12 で実装済み（`Shift`＋クリックの新ウィンドウ、全ウィンドウ共有の `closed_tabs`、上限50件の永続化、起動時の複数ウィンドウ復元、元のウィンドウへの復元、任意のウィンドウの独立した close）。
- 保存（WritePlan）と購読（subscribe/resume）、basis 確認は専用 worker。その他のデータ取得は UI スレッドの同期 RPC。
- `ContentId` ごとの `DocumentBuffer` はプロセス共有で、複数ウィンドウ・複数の面で共有する（W-12）。本文エディタのハンドルは `BufferView` として view_id（タブごと）で保持し、最初のビューを primary として既存の `buffer.host/editor/cells` に残す。2つ目以降のウィンドウは別ハンドルを使う。fold はタブ固有の Signal、埋め込み折りたたみは widget ローカル。バッファのライフサイクルは `FolioCore` の全ウィンドウ tabs からの到達可能性で判定する。`title_draft` / `saved_title` は buffer 単位で、複数 view で共有する。
- 共有 Undo/Redo は未実装。anti-webui の Undo 履歴は `text_editor` ノード（`EditorRef`）単位で、`EditorData.undo` は private で、非記録 setter はない（vendored `anti-webui-core` で `EditorRef::undo` / `redo` は公開されたが、共有 Undo の土台にはなっていない）。共有 Signal に束縛された各エディタは他面の編集を programmatic sync として undo 履歴に記録するため、未編集の別ウィンドウで `Ctrl+Z` すると他ウィンドウの編集が戻る。`on_change` の重複通知自体は `DocumentBuffer.last_change` で処理を1回に抑えた（フレームワークの callback は発火する）。`DocumentBuffer` 側の共有 Undo は `Ctrl+Z` 横取り＋per-view undo 実装が必要。
- カーソル写像: 置換範囲の内側にいるカーソルは挿入末尾（`start + new_len`）へ移る（削除なら `start` と一致）。位置は書記素クラスタ境界へ丸める（`third_party/anti-webui-core` の vendoring で結合文字・絵文字の途中にカーソルは入らない。2026-12-23）。
- ウィンドウ管理: ウィンドウは閉じる順序を問わず独立して閉じられ、最後のウィンドウを閉じるとアプリが終了する。`anti-webui-app` 0.1.0 を `third_party/anti-webui-app` に vendoring し、workspace の `[patch."https://github.com/bea4dev/AntiWebUI"]` で差し替えた（変更は runner のウィンドウ終了処理のみ。最初のウィンドウの終了で全ウィンドウを閉じる特別扱いを削除し、最後のウィンドウが閉じたときにスレッドを終える）。最後のウィンドウの close は全 buffer を flush し、そのウィンドウのタブを `SessionFile` のフォールバックとして保存する。非最後のウィンドウは自分のタブ＋到達可能な埋め込みのみ flush する。`Ctrl+Shift+T` は元のウィンドウが開いていればそのウィンドウへタブを戻してフォーカスし、無ければ同じ `window_id` で新しいウィンドウを作る。`Shift`＋クリック（NewWindow）の heading fragment も新ウィンドウで適用する。旧シェルは 2026-12-24 に削除した。`SessionFile` の旧 `tabs`/`active` は後方互換で読む。W-10 の未変換フェンス遷移は範囲外。
- 保存は WritePlan 単位で `request_id` / `edit_token` / `basis` を管理し、`save_generation` で後続入力を守る。送信と待機は保存 worker、結果不明は同一 `request_id` で再試行し、受領結果の `sequence` と購読 `changes` の `sequence` を照合する。競合は検出・表示して自動保存を止めるが、フィールド単位のマージと解決 UI は持たない。提供するのは下書きレベルの2操作（読み直す／この端末の下書きで上書き）だけで、正となる解決はノードアプリの画面（D-42・C-11）。Linux にはノードアプリの入口が無いため、競合画面への誘導は未実装。
- 埋め込みのその場編集は深さ1–2まで。深さ3は読み取り専用、深さ4以上は通常のリンク、フラグメント付き・自己・循環は読み取り専用。リンク解除は Android と同じ単純解除で、要件 §5.3 も単純解除に合わせて更新済み（2択確認ダイアログは将来の検討）。解除できるのは深さ1–2のページ埋め込み・snippet の `![[id]]` と `!` フェンス・`!{{ }}` クエリ・解決済み Interpreter・未解決の非 Interpreter 埋め込みの既存メニュー。フラグメント付き埋め込み・深さ3は読み取り専用でキャップにメニューを出さないため解除不可。深さ4以上のリンクフォールバックにもメニューなし。読み取り専用プレビュー内のネスト埋め込みは編集欄ハンドルを持たないため解除メニューなし。未解決 Interpreter・未接続／エラー行は解除不可（再実行のみ）。メニューは「ページで開く」「リンク解除」の2項目（2026-12-24 に「編集」を廃止）。解決済み埋め込みは深さ3も折りたたみシェブロンで畳め、折りたたみ時は上キャップの下2隅も角丸10px。フラグメント（`#heading`）の切り出し、循環の表示、埋め込みの同名選択は無い（フラグメント埋め込みのプレビューはページ全体のまま）。snippet は等幅＋行番号で、`SyntaxPalette` により着色する（未知言語・64KB 超・文法の初回コンパイル完了まではプレーン）。埋め込みフォーカス時の `Ctrl+E` キーヒントは、キー処理を配線しないヒントは誤誘導になるため表示しない。入れ子のキャップの高さは 40px のまま。埋め込みキャッシュの prefetch は root 単位で、root 非依存の共有キャッシュ化は未実施。`pending_workspace` は単一スロットで複数 view の調整はしない。
- 埋め込み先の Undo は `text_editor` ノード単位でタブ／埋め込み箇所ごとに独立し、共有バッファの文書全体の履歴にはならない（W-12 で共有バッファは入ったが Undo は残る）。埋め込み先のタイトル編集は対象外。Write 権限なしの読み取り専用＋ロック表示は未対応（`WikiSource` に権限情報が無い）。参照が外れた埋め込み先の保存失敗はバッファを保持して再試行するが、ホスト画面への通知は無い。`prefetch_one` の summaries Vec clone は残る。
- Interpreter の残制限: 遠隔ノードの provider は未対応。組み込み Wiki provider は `wiki/links` / `wiki/outline` / `wiki/transclude` で、入力は対象ページ `id` と、`wiki/links` の `include`（`outgoing` / `backlinks` / `two_hop`、省略時は全部）・`limit`（1〜200、省略時50）、`wiki/transclude` の `depth`（1〜3、省略時1）。全3種とも manifest schema で未知キー・型不一致・範囲外を拒否する。Folio GUI は `![provider(args)]` を汎用引数パーサ（`source::parse_interpreter_args`）で解釈し、空・JSON オブジェクト・`key: value` 列（裸識別子と配列を含む）を扱う。`id` は未指定時だけ埋め込み先 ID を補い、構文不正は RPC を送らず静かな `invalid_input` を表示する。`input_schema` からの引数フォーム生成と `query(...)` 変換は未実装。呼び出しは worker で非同期、一覧はバックグラウンドの watch で追従するが、展開コピーは同期 RPC のまま。stale の TTL 表示・取得時刻表示は持たず、fingerprint が他ページの版一覧を含むため無関係なページ更新でも再実行され得る。ページ内から Interpreter 埋め込みを削除しても再実行カウンタはそのページのタブ終了／buffer 解放まで残る。`Unresolved` プレースホルダは prefetch 完了まで一時的に表示される。
- 添付画像の残制限: 生 `image/*` MIME のドロップは未配線（`text/uri-list` のファイルパスのみ）。幅広画像のブレイクアウトは実装済み（intrinsic width > 800px の画像を最大 80px/側、狭い窓では縮小）。カードのサムネイルは `Summary.thumbnail` があるとき実画像を高さ128px・`contain` で表示し、未取得のときだけプレースホルダを出す。SVG の `width` / `height` は無し。node backend の添付は画像（`image/*`）のみ登録でき、`attachment_gc` は node 所有の原本を削除せず参照集合を返す。GUI の添付キャッシュはメモリのみで、`(ContentId, hash)` キー＋LRU 上限8件。ソケット行上限 16 MiB のメモリ影響がある（node の I/O・hash・base64 は lock 外）。モックのドロップ中オーバーレイ「離すと挿入」とライトボックスの Esc キーチップは未実装（AntiWebUI に外部ドラッグ中の状態通知が無い）。スクリム濃度はモックと差がある。D-20 は SQLite BLOB で、wiki-server は node の原本を `original-prepare` / `original-open` で扱う。カードのフェードは home.elyx と links.elyx で値が異なるため links 側に統一した（2026-12-23 の実UIフィードバックで高さ26px・オーバーフロー時のみ・コンテンツ下端基準に統一）。アイコンは Lucide（同梱 `assets/lucide.ttf` の専用フォントグリフ。SVG ではない）。
- IME preedit 中の外部更新／reload の保留は 50ms のタイマー待ちで最大約50ms遅延する。購読 `changes` も Content ごとに最新を1件だけ保留し、変換終了後は clean なら反映、dirty なら下書きを保持して競合へ移す。workspace read の install 時は dirty／`save_generation` を確認し、保留中の編集があれば破棄して上書きしない。`pending_workspace` は単一スロット。
- ブレイクアウトは幅広画像のみで、表・コード・埋め込み・Interpreter・`!{{ }}` の合成ブロックは本文 800px 内に収める。幅広画像は intrinsic width が 800px を超えるとき最大 80px/側まで広げ、狭い窓では縮む。
- `!{{ query }}` の collection は `wiki-core::collection` の対応部分集合（`kind=<kind>` と `<namespace>.<key>=<値>` の完全一致をカンマ区切り AND）を `WikiSource` の summaries（kind・属性）だけで評価し、ID 昇順・重複除去・祖先除外で並べる。一致項目の本文はキャッシュ済みバッファを優先し、無ければ前読みで `workspace` を読んで最大100件まで表示し、一覧の版が変わったときだけ再解決する。構文エラーは `Embed::Query.terms = None`、評価器は `CollectionCandidate` / `collection_matches` / `select_collection` / `COLLECTION_MAX_ITEMS`。`!{{ }}` の比較条件・`sort=` は未実装（条件は kind と文字列属性の完全一致、並びは ID 順）。
- 削除の入口は `Ctrl+I` のアクティブページのみ。最後の1タブを削除すると空のセッションを保存するが、次回起動は先頭ページを開く。
- パレットの空入力は Frecency 上位20件まで。今日のページがその一覧に含まれるときは末尾のデイリー行を出さない（design §7 の「末尾にデイリー行」との差分。性能と重複回避のため）。パレット／カレンダーのスクリムは、モーダル中に背面の top bar を操作させない安全上の理由で全画面のまま（モックは top 42px から）。スクリム濃度もモックと差がある。
- デイリーは `wiki.period=daily` / `wiki.date` / `wiki.template` を書き、テンプレートを `{変数|フィルタ}` で展開して作る。テンプレート未存在・不正時は `# YYYY-MM-DD\n\n` にフォールバックし、属性は付ける。既存デイリーとカレンダーの印は `wiki.period` / `wiki.date` を第一優先とし、旧 ISO タイトルのページも後方互換で扱う。
- 設定コマンドは §4.3 の設定モーダルを開く。値は `wiki-server` の `settings_get` / `settings_update` で解決・更新する。
- auto-surround はキー入力だけが対象。IME の確定経路を通った記号は文字として入る（制限）。
- コードブロックは編集中に言語ラベル・行番号・コピーのクロームを隠す。編集中の本文も `LineLook` で `SyntaxPalette` の色を当てる。閉じたコードブロックのプレビューは単一 `highlight` API の色を `dyn_view` で行ごとに描き、文法の ready に追従する。未知言語・空言語・64KB 超・文法の初回コンパイル完了まではプレーン表示。着色は直接 `tree-sitter`（各言語 grammar、`tree-sitter-ledger`、`tree-sitter-nix`）で行い、`anti-webui` の `code` フィーチャーには依存しない。
- `Shift`＋クリック（本文リンク・本文下のカード・ホームのカード）は W-12 で新しいウィンドウを開く（`LinkGesture::NewWindow` → `open_window`）。未解決リンクは新ウィンドウで作成し、同名候補は chooser の gesture と heading fragment を維持する。heading fragment ジャンプは Current と NewWindow の両方で適用し、新ウィンドウではマウント待ちの `pending_fragment` 経由で行う。中クリックは結び付けていない。AntiWebUI が中押しで X11 のプライマリ選択を貼り付けるため、中クリックの裏タブ遷移は D-52 から逸脱する。
- 同名リンクで「今後もこのページを開く」を付けて開いたとき、通常クリックではタブ置換により元ページの buffer が release されるため、直後に戻っても正規化の undo 履歴は残らない（背景タブで開いた場合は undo 可）。
- `Ctrl+I` の `user.*` プロパティは workspace RPC の `PageInfo.attributes` で取得し、read-only の素の行（箱なし）で表示する。編集・追加・削除は未実装。語数・タグ・別名・種類の行は出さない。2026-12-24 に更新/作成のアイコンを廃止してテキストのみにし、`PageInfo.created_at`/`updated_at` をローカル `YYYY-MM-DD HH:MM` に統一表示するよう変更した。
- `Ctrl+I` はアクティブタブ（ホスト）の情報を表示し、埋め込み内の編集から開いた場合もホストの情報・ホストへのフォーカス復帰になる（制限として記録）。
- モックアップのチェックボックス文言は「常に」だが、[design.md](design.md) §9 は「今後もこのページを開く」で実装は design に一致（モック間の不整合として design を正とした）。
- タイトルと本文の H1 の同期は、本文の最初の非空行が正確に `# <旧タイトル>` のときだけ。
- 箇条書きガター・折りたたみ・タスクリスト・インデントガイドの残制限: 折り返しのある論理行ではガイドは最初の視覚行のみ。PageUp/PageDown は hidden block をスキップしない。Code/Table/Embed を子に含む項目は fold 自体を拒否（部分折りたたみなし）。埋め込み内エディタは fold なし。ガイド x は2バイト=1レベルの近似（`anchor = indent_bytes-1`、`x = depth*33 + 9`）で、タブ/スペース混在でずれ得る。ヒットエリアはチェック 16px / シェブロン 18×22px（推奨 28px より小さい）。折りたたみ省略記号はソースではなく非編集ウィジェット。Android の Kotlin 実装は `folio-ffi` の `ListControl` を共有するよう移行したが、Android のビルド検証は環境上未実施。
- 表のセルは Enter とフォーカス喪失で確定する。確定後の再構築でフォーカスは戻るが、カーソル位置は 0 に戻る。確定していないセルの下書きはタブ終了・ウィンドウ終了で破棄される。
- セッション復元は複数ウィンドウのタブとアクティブなタブ、および `closed_tabs`（W-12）。`SessionWindow` は安定した `id: u64` を持ち、`closed_tabs` の `window_id` で元のウィンドウへ戻す。最初のウィンドウは同期復元、残りは layout 内で `open_window` して復元する。旧 `tabs`/`active` も後方互換で読む。旧シェルは 2026-12-24 に削除した。`SessionFile` の旧 `tabs`/`active` は後方互換で読む。スナップショットでは復元しない。

## 4. Android

`android/folio`（`dev.satler.folio`）。Compose。画面設計は [android-design.md](android-design.md)。

### 動くもの

| 機能 | 実装 |
|---|---|
| 接続・承認・購読・索引・競合の解析 | `FolioViewModel.kt`、`Page.kt` |
| ホーム（デイリーのカード・最近・すべて）・すべてのページ（更新順/大きい順/孤立のセグメント、月見出し、リンク数）・下部ナビのメニュー（ホーム）・最後に開いたページの復帰 | `FolioApp.kt`、`FolioViewModel.kt`、`RecentStore.kt` |
| 検索（ノードの Search API、ページ/本文のグループ、API の本文抜粋、空ページ、『X』を作る。テンプレート選択も Search API） | `Search.kt`、`FolioViewModel.kt`、`FolioApp.kt` |
| ページ面（大きなタイトル、リンクパネル、未作成リンクの作成） | `PageChrome.kt`、`LinkPanel.kt`、`Links.kt`、`FolioApp.kt` |
| リンクパネル（直リンクと 2 hop の1本のリスト、オーバースクロール／下部ナビ、0件は無効） | `Links.kt`、`LinkPanel.kt`、`FolioApp.kt` |
| リンク元の行だけタイトル前に小さめのアイコン。未作成・参照不可の印をやめ、未解決リンクは灰色のタイトル。空ページの印は付けない | `Links.kt`、`LinkPanel.kt` |
| 同名タイトルのリンクは下部シートで候補を選ぶ。上部に「同名のページがあります」とページ名、候補行はページ名を繰り返さず本文プレビューを4行まで出し、「今回だけ」か「常に（本文のリンクを `[[id:…|表示名]]` に正規化）」を選ぶ。埋め込みの同名表示は従来どおり | `LinkSelection.kt`、`FolioApp.kt`、`LinkPanel.kt`、`InlineText.kt`、`Page.kt` |
| 未作成リンクは破線下線。本文は `MissingLinkBody`（`#9D9BA4`）で本文とのコントラストを抑え、リンクパネルは灰色の `MissingLink` と分ける。読み取り面でも同じ表示で、タップで作成・同名選択 | `InlineText.kt`、`LinkUnderline.kt`、`LivePreview.kt`、`EditorTextRun.kt`、`DocumentView.kt`、`LinkPanel.kt`、`FolioTheme.kt` |
| 読み取り面（埋め込み先・リンク先ダイアログ）を編集面と同じ `BodyTextSize`・行高・リスト記号・チェックボックスアイコン・インデントガイドにする | `DocumentView.kt`、`CollectionEmbed.kt` |
| 編集画面の接続失敗帯を削除し、右上の状態点（失敗時はタップで再試行）に一本化 | `FolioApp.kt` |
| 検索を開いたときは常に検索欄へフォーカス。リンク補完の候補と「作る」は通常ページだけを対象にする（設定は `harmion-settings` 単独 kind で購読外） | `FolioApp.kt` |
| 48dp 未満だったタップ領域（埋め込みキャップの「⋯」、コードのコピー・削除、表ツールバー、日付の矢印、検索欄のクリア）を拡大 | `DocumentView.kt`、`CodeBlock.kt`、`TableEditor.kt`、`FolioApp.kt` |
| 下部ナビのメニュー（ページ操作、ホーム・デイリー・一覧・テンプレート・同期・設定）と、検索/一覧から開いたページの戻り先の保持 | `FolioApp.kt`、`FolioViewModel.kt` |
| 本文タイトルのタップで変更（デイリーは除く）。上バーの重複タイトルを廃止 | `PageChrome.kt`、`FolioApp.kt` |
| IME 変換中は変換範囲だけを素のまま保ち、同じ行の確定済みリンクの色を変えない | `LivePreview.kt` |
| リンク候補は一致の強さが同じなら frecency 順。空クエリも frecency 順 | `Completion.kt`、`RecentStore.kt`、`FolioApp.kt` |
| 箇条書きの入れ替えは同じ親の連続した兄弟だけ。空行・別ブロックをまたがない | `outline_edit.rs`、`OutlineEdit.kt` |
| 編集バーの見出しは `#`、リンクは `[[]]` で示し、アウトデント・インデントを横スクロール外に固定。操作を幅 38dp・間隔 0 に詰め、箇条書きまで見えるようにする | `FolioApp.kt` |
| リンク一覧の 2 hop 入口も普通の行と同じ間隔・ヘアラインで区切る | `LinkPanel.kt` |
| 下部ナビと編集バーを同じ位置・高さの重ね面にし、ナビは横に開いて切り替える。編集開始・カーソル移動・IME 表示中にカーソル行を自動スクロール | `FolioApp.kt`、`EditorTextRun.kt` |
| 自分の保存の本文指紋・版 ID を端末に永続化し、再起動後のキャッシュ復元でも別端末の更新と誤認しない | `SaveRules.kt`、`WriteLogStore.kt`、`FolioViewModel.kt` |
| 表の行判定・セル分割で wikilink 内の `|` を区切りにしない（Scrapbox 取り込みの infobox の直後のリンク行が表に吸収されない） | `crates/wiki-core/src/document.rs` |
| 設定（`harmion-settings` の `harmion.timezone` / `harmion.day-start` 編集、IANA / `HH:MM` 検証、`folio.daily-template` のクラスタ保存、409 時の最新再読込＋変更キー再適用） | `FolioSettings.kt`、`FolioSettingsContent.kt`、`FolioSettingsSync.kt` |
| デイリー（今日のデイリー、設定の `folio.daily-template`、ISO 日付タイトル、`wiki.period=daily` / `wiki.date` / `wiki.template` = テンプレートの Content ID、前日/翌日。`harmion.timezone` + `harmion.day-start` の論理日と `{now}`。無い日はテンプレートから生成） | `SaveRulesDaily.kt`、`Template.kt`、`FolioViewModel.kt`、`FolioApp.kt` |
| タイトル変更（`wiki.title`。デイリーの期間タイトルは変更しない） | `FolioViewModel.kt`、`PageChrome.kt` |
| テンプレートから作る（一覧・プレビュー、`{title}` / `{today}` / `{yesterday}` と strftime 風の書式） | `Template.kt`、`FolioApp.kt` |
| プロパティ（折りたたみ、`user.*` だけを表で表示・追加・編集・削除。`wiki.*` と他アプリは出さない） | `Page.kt`、`FolioViewModel.kt`、`FolioApp.kt` |
| アバウト（バージョン、ビルド種別・時刻・パッケージ・コミット・ブランチ、AboutLibraries とネイティブのライセンス） | `build.gradle.kts`、`FolioApp.kt` |
| エディタ（文書1本、テキスト連続＋表/コード/埋め込みのウィジェット、下書きの即時保存・デバウンス・失敗表示・遠隔更新の検知） | `EditorDocument.kt`、`EditorTextRun.kt`、`FolioViewModel.kt`、`FolioApp.kt` |
| 競合中・保存中は、新規作成・デイリー・他ページへの移動を開かない（本文は下書きに残る） | `FolioViewModel.kt` |
| タブ（新規・一覧・切替・個別に閉じる）と下部ナビの戻る・進む（タブごとのページ履歴。移動前に下書きを保存する） | `FolioApp.kt`、`FolioViewModel.kt`、`Navigation.kt` |
| 箇条書きのインデントガイド（同じ深さの項目が続く間は途切れさせない）。子ブロックを挟む親兄弟は親のインデント位置の破線でつなぐ。実線と破線は同じ深さで同じ x に置き、破線は 3dp/6dp の間隔で薄くする。fold は左ガターに出し、本文をずらさない | `EditorTextRun.kt`、`ListControls.kt`、`LivePreview.kt`、`DocumentView.kt` |
| エディタの常設ツールバー（選択時は書式、カーソル時は折りたたみ・上下移動、undo/redo、コードブロック挿入） | `EditorTextRun.kt`、`EditorHistory.kt`、`FolioApp.kt` |
| アウトライナー（点のタップで折りたたみ、ツールバーと Alt+↑/↓ で兄弟内を上下移動） | `OutlineEdit.kt`、`LivePreview.kt`、`FolioApp.kt` |
| 本文リンクのタップ（解決済みは開く、未作成は作る。コード内のリンクは除外） | `EditorTextRun.kt`、`OutlineEdit.kt` |
| 文書全体の undo/redo（本文。Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y） | `EditorHistory.kt`、`FolioApp.kt` |
| インラインのライブプレビュー（見出し・強調・コード・リンク・リスト・引用。カーソル行は生、他行は記号を隠す） | `LivePreview.kt` |
| 引用（ツールバーで `>` を切替。空行でも付けられ、連続行のグループは core の `Quote` ブロックから取る） | `Outliner.kt`、`DocumentView.kt`、`LivePreview.kt`、`wiki-core` |
| コードブロック（言語ラベル、行番号、コピー、行背景、フォーカス外のフェンス非表示、Highlights の18言語 + ledger） | `CodeHighlight.kt`、`CodeBlock.kt`、`FolioApp.kt` |
| 入力が止まったときの再解析（新しく書いたコードフェンス・表・`![[...]]` をその場でウィジェット化） | `FolioApp.kt`、`EditorDocument.kt` |
| リストの Enter 継続・空項目のアウトデント、Tab/Shift+Tab、行頭 Backspace（設定で Enter 継続を無効化） | `ListContinuation.kt`、`Outliner.kt`、`FolioApp.kt` |
| 表エディタ（セル直接編集、行・列・整列。セル編集中は IME 上の表ツールバーを出す） | `TableEdit.kt`、`TableEditor.kt`、`FolioApp.kt` |
| 埋め込みのキャップ（折りたたみ／開く、ページで開く、取り込み先のその場編集、取り込みを解除、冒頭プレビュー、深さ3・循環の表示）。その場編集は保存に失敗したまま閉じず、再試行・破棄を確認する | `DocumentView.kt`、`EmbeddedEditor.kt`、`FolioApp.kt` |
| `[[` の補完（ページタイトル・『X』を作る。作成できたらリンクを完成させ、作成先を新しいタブで開いて元のタブを残す）とツールバーの書式（太字・リンク・見出し・箇条書き・インデント/アウトデント。リンクは `[[ ]]` を同時に入れて内側にカーソルを置く） | `Completion.kt`、`Outliner.kt`、`EditorTextRun.kt`、`FolioApp.kt` |
| 設定（デイリーのテンプレート、本文の文字の大きさ、箇条書きの自動継続、ノードの状態、アバウト） | `SettingsStore.kt`、`BodyTextSize.kt`、`FolioApp.kt` |
| 日時はノードの `created_at` / `updated_at` を読み、アプリは `wiki.updated_at` を書かない。`view` が `null` の保存は削除と扱わず、receipt の `edit_token` と `updated_at` を使う | `FolioViewModel.kt`、`Page.kt`、SDK `Session.kt` |
| 本文末尾の改行の正規化（`wiki_core::normalize_body`。Android は `folio-ffi`、Desktop/Neovim は wiki-server から同じ関数） | `crates/wiki-core`、`crates/folio-ffi`、`apps/wiki-server` |
| 作成時の `wiki.type` / `wiki.schema` | `FolioViewModel.kt` |
| ページごとの下書きの永続化と復帰（別ページの編集で上書きしない） | `DraftStore.kt`、`FolioViewModel.kt` |
| 購読キャッシュ（起動時とオフラインの表示、本文・リンク・検索・デイリー） | `Harmion.loadSaved`、`Session.observeCached`、`FolioViewModel.preloadCache`。表示は保存済みスナップショット、書込みは接続中のみ。保存済みの主体と接続先の node が違えば表示しない |
| M-4 / W-3 の collection と任意 Kind への ID リンク | `wiki-core` が条件を解析し、Folio が Query／Subscribe の結果を ID 順で展開する。画像埋め込みを既存描画で表示し、索引外の ID を読み取り専用で開く。[表示契約](daily-note.md#4-合成の指定d-36) |
| ページ削除（確認、ノード受理後に一覧・最近・下書きから除去） | `FolioViewModel.delete`、`DeletePageDialog` |
| 競合（項目別の表示と、「解決」からノードアプリの競合画面を content_id 付きで開く） | `FolioApp.kt`、SDK `NodeConflicts.kt` |
| 復帰時の再接続と同期の再開（購読の開き直し、未送信本文の再送） | `MainActivity.kt`、`FolioViewModel.kt` |
| 購読の自分の保存エコーと遠隔更新の区別（本文の版 ID、送信済み本文、下書き） | `FolioViewModel.kt`、`SaveRules.kt` |
| 結果不明の本文保存の回収（同じ request_id の再送を次の本文より先に行う） | `FolioViewModel.kt` |
| キャッシュ表示中の書き込み（本文・タイトル・プロパティ・削除・テンプレート種別・埋め込み保存）の前にノードの現在の編集元を取得し、下書きの base と edit token を receipt・再送・再起動で最新へ保つ | `FolioViewModel.kt`、`SaveRules.kt`、`WriteLogStore.kt` |
| 認可確認で discovery の一時失敗を再試行し、承認待ちからの復帰で承認を再開。接続開始から live スナップショットまでを watchdog で打ち切る | `Session.kt`、`NodeClient.kt`、`FolioViewModel.kt` |

- 310 unit テストが通る（2026-12-17）。`buildRustHost` がホスト用 `libfolio_core.so` を作り、JVM テストが JNA 経由で UniFFI を呼ぶ。CI は `:folio:lintDebug` も実行する。ページ別の下書き（`DraftStore`）、離脱ガード、購読エコーと版 ID の判定、結果不明保存の回収条件、復帰判定、リンク一覧の統合（相互リンク・直リンク優先・2 hop の経由）はテストする。`FolioViewModel` の保存・競合・削除の経路とダイアログの UI テストは無い。

### できないこと・未確認

- collection の一般の比較条件と並び順指定、週次・月次は未実装。
- 解釈（`![provider(...)]`）はマーカー表示だけで、結果を描画しない。
- 競合は項目ごとに表示し、「解決」からノードアプリの競合画面を content_id 付きで開く（C-11）。解決はノードアプリで行い、Folio は解決操作を持たない。解決後の本文は購読で反映され、編集中なら「別の端末で更新されました」から読み直すか上書きを選ぶ。
- 本文の版 ID `body_update_id` を保存結果の `update_id` と照合する。旧ノードはこのフィールドを返さないため、`updated_at` と送信済み本文でフォールバックする。`updated_at` は表示用で因果順序ではない（要件 3.1）。
- 結果不明の本文保存は、プロセス内で同じ request_id の再送を行い、receipt を回収してから次の本文を送る。回収できない間は下書きを保持し、保存失敗として表示する。プロセス終了をまたぐ回収、画像付き保存、一括保存は対象外。
- 他端末で削除された、または読み取り権限を失ったページは購読から消える。編集画面は閉じるが、端末の下書きは消さない（ノードが受理していない編集は復元できず、競合画面にも出ない。[android-design §11](android-design.md#11-競合オフライン)）。ページが再び読めるようになったときだけ再送する。
- 検索はノードの Search API。入力は150msのデバウンス後に問い合わせ、1回最大50件（32件ページの続きを取得）、`wiki.title`・`wiki.aliases`・`wiki.name`・`wiki.format`・`wiki.language`・本文を対象にし、`kind=wiki` で絞る。購読済みページのローカル全文検索は持たない。ノードが応答できない間は検索できず、エラーを表示する。Query 相当のフィルター編集 UI（§24）は無い。
- ノードが落ちている間は、最後に購読したスナップショットを表示する。編集は下書きに残るが、保存・作成・削除はノードに届くまで失敗する（D-43 の SDK キャッシュを接続した）。
- 編集メニューから端末の画像を選んで本文に挿入できる。原本が未到着の場合はファイル名を表示し、再読み込みできる。
- ページ削除はアプリから行え、確認のうえノードの受理後に一覧から消える。取り消しは無く、復元は管理ツールで行う。競合中のページは削除できない。
- `#^block` 参照は未対応。補完のキーボード操作は未実装。`![[` は `[[` の補完として動く（`!` を残したまま `![[タイトル]]` になる。2026-12-01）。`!{{` の補完は未対応。
- アウトライナーのドラッグ並べ替えは未実装（上下移動のみ）。複数項目にまたがる選択範囲の移動も未対応。
- 折りたたみは1つのテキスト欄内の部分木だけ。表・埋め込みをまたぐ部分木は畳めない。
- undo は本文のみで、プロパティ・折りたたみ状態・ページ移動は対象外。
- コードの着色は `dev.snipme:highlights`（Apache-2.0）に委譲している。Rust/Kotlin/Java/Python/JavaScript/TypeScript/C/C++/C#/Go/Swift/Ruby/PHP/Bash/Dart/Perl/CoffeeScript と、JavaScript 文法を使う JSON に対応する。HTML/CSS/SQL/YAML/TOML はライブラリ非対応のためプレーンテキスト。`ledger`/`hledger` はライブラリに文法がないため、日付・状態・勘定科目・金額・`;` コメントだけの小さな専用ハイライタで補っている。コードブロックはフォーカス外ではフェンスを隠した CodeView、フォーカス中は生のフェンス付き CodeEditor を出す。高さが変わらないよう、CodeView はフェンス分の余白を確保する。
- 日時はノードが返す `created_at` / `updated_at` を使う。それ以前のノードでは `wiki.updated_at` 属性へフォールバックし、どちらも無いページは日付が空で一覧の月見出しが平坦になる。
- 実機の IME 挙動と、ダイアログ・Home の UI テストは未整備。
- リンクパネルの上スワイプは、本文末尾で始まり、48dp 以上・600dp/s 以上のときに開く（暫定値）。通常のスクロールや慣性で末尾に着いただけでは開かない。しきい値は実機で調整する。
- 2026-12-09 のエミュレータ確認: ページ下部のリンク一覧が消え、下部ナビの「リンク」と末尾の上スワイプで同じパネルが開いた。バックリンクは「リンク元」の見出しなしで直リンクと同じ行に出た。テスト用ページを購読キャッシュに追加し、直リンク→経由行→ガイド付きの子、子の15sp/500・13spの2行、色を落とさないことを確認した。ノードアプリは起動したが Folio はオフラインのままで、ノードDBではなく購読キャッシュでの確認。
- モックとの比較で、ガイドが左端・子のインデント14dpだったのを、モックのガイド12dp・子27dpに修正した。シートの上角22dp、経由行の下余白10dp、ヘッダとリストの余白も合わせた。件数表示は削除した。修正後のパネルはエミュレータで確認した（上記のキャッシュ）。

## 5. 残作業（roadmap の ID）

| ID | 内容 | 状態 |
|---|---|---|
| W-9 | 領域つきエディタで複数 Content を1枚として編集する | Android の文書エディタと取り込み先のその場編集（深さ2、本文・タイトル・プロパティ・表）は実装済み。フラグメント付き取り込みと競合時の取り込み UI が残る。**Desktop のインライン編集は W-11 で実装する**（この項目では追わない） |
| W-10 | snippet 変換の1回保存化 | 未着手。C-8 の後 |
| W-11 | Desktop の作り直し（シェル・視覚言語・編集面） | 一部実装（Folio シェルが既定）。Folio シェル（常設クロームなし・タブと履歴・`ContentId` ごとのバッファ・自動保存・表セルのその場編集・auto-surround・コードブロックのクロームと直接 `tree-sitter` の単一パイプラインによるハイライト（独立 `SyntaxPalette`、組み込み16言語（Nix を含む）＋ledger/hledger）・埋め込みの表示と深さ1–2のその場編集・埋め込みのリンク解除・Interpreter の表示と再実行・本文リンクの遷移・同名リンクのチェックボックスによる正規化・`Ctrl+I` のメタ情報・プロパティ・タイトル編集・競合の検出と下書きの2操作・ホーム・本文下のリンクと2-hop・コマンドパレット（「Neovim で開く」と「そのままコピー」「展開してコピー」を含む）・日付オーバーレイとカレンダー・`Ctrl+D` のデイリー・箇条書きガター/折りたたみ・タスクリスト・インデントガイド・IBM Plex Sans JP / Monaspace Argon のフォント・IME preedit 抑制・ブレイクアウト・削除確認・添付画像・Elyx モックに寄せるデザイン修正・統合レビューで見つかった不具合の修正・モック監査の P0/P1 修正（86cfa48・df9a5fe・71ae80c・e4f56b2。タブバー 42px/タブ 36px、Lucide のアイコン、インスペクタの `user.*` read-only とフッター、ホーム/リンクの中央寄せグリッドとサムネイル、表・コード・タスク・入れ子リストの調整）・実UIフィードバック修正（eceacb3。カード4辺18pxパディングとオーバーフロー時のみの下端フェード、画像帯 88→48px、カード間16px/由来境界32px、下120px、表の外枠と縦罫線、ブロック角丸10pxと下端ボーダー統合、インデントガイドの親マーカー基準）・実UIフィードバック第2弾（埋め込み折りたたみ4隅角丸/フォーカス背景のみ/深さ3折りたたみ/メニュー2項目、パレット区切り・Hレベル、カレンダー可変週、ライトボックス濃スクリム、インスペクタ素の行と分表示、server `created_at`/`updated_at`）、`--line-look-proof` で編集面の実証。2026-12-24 に旧シェルを削除し、Folio シェルを既定にした。デイリーは ISO タイトルと本文だけの暫定で、設定は「設定」ページを開く暫定。W-11 の残りは Elyx 比較で残ったデザイン差分（フォーカス時の `Ctrl+E` ヒント、埋め込み解除の2択確認ダイアログ）。2-hop の子の行間重複は P2 として残置。`user.*` の編集/追加/削除、ガイドのタブ/スペース混在近似も残る。リンク解除は Android と同じ単純解除で、フラグメント付き埋め込み・深さ3・深さ4以上のリンクフォールバック・読み取り専用プレビュー内のネスト埋め込み・未解決 Interpreter・未接続/エラー行は解除できない。2択確認ダイアログは将来の検討（要件 §5.3 は単純解除に更新）。箇条書きガター/折りたたみ・タスクリスト・インデントガイドは実装済み（制限付き: 折り返し行は最初の視覚行のみ・PageUp/PageDown は隠れ行をスキップしない・Code/Table/Embed を子に含む項目は fold 不可・埋め込み内は fold なし・ヒットエリア 16/18px・省略記号は非編集ウィジェット・Android は `folio-ffi` の `ListControl` を共有するがビルド未検証）（前提: D-51〜D-59）。正本は [design.md](design.md) |
| W-12 | Desktop の複数ウィンドウと本文バッファ | 一部実装（マージ 9fd1870・コミット a09ac70。残制限の修正 0c85941・7690b7f）。`FolioCore`（プロセス共有）とウィンドウごとの `FolioState`、`DocumentBuffer` と `BufferView` の分離、複数ウィンドウ（`Shift`＋クリックの新ウィンドウ、独立したタブ・履歴・モーダル・フォーカス、共有バッファ）、`Ctrl+Shift+T` の閉じたタブ履歴（全ウィンドウ共有・上限50件・永続化・元のウィンドウへの復元、元が無ければ同じ `window_id` で再作成）、起動時の複数ウィンドウ復元、全ウィンドウからの到達可能性によるバッファ解放、ウィンドウ close の flush と session 保存、削除の全ウィンドウ波及、任意のウィンドウの独立した close（`anti-webui-app` 0.1.0 の vendoring で runner の最初のウィンドウ制約を解消）、NewWindow の heading fragment を実装した。カーソル写像は `anti-webui-core` の vendoring で書記素クラスタ境界へ丸める。W-12 の残りは共有 Undo/Redo のみ（anti-webui の Undo 履歴が `EditorRef` 単位で、未編集の別ウィンドウの `Ctrl+Z` が他ウィンドウの編集を戻す）。未変換フェンスの遷移（W-10/C-8）は範囲外。正本は [text-buffer.md](text-buffer.md) |
| C-8 | 複数 Content のバッチ受理（原子性） | 実装済み。Android は未保存の親本文と埋め込み先の編集を一括保存。応答喪失時は下書きに保存した要求を元の認可先で再開する。画像登録は専用の原子的保存を使う。Desktop の snippet 変換は W-10 |
| W-4 | 起動時スナップショットをやめ、Subscribe に繋ぐ | 実装済み（2026-12-25）。server の subscribe/resume・有界変更ログ・node 購読ポンプ、GUI の購読 worker・snapshot の一括公開・changes のバッチ適用・in-flight 保存との順序制御・cursor の接続先/条件スコープと永続化・reset_required の再購読・購読非対応 server の watch/明示 refresh fallback。`watch` RPC は互換維持。Android は SDK の購読を使う |
| W-5 | 添付画像・SVG の埋め込み表示 | Android は実装済み。Desktop も 2026-12-22 に対応済み（制限付き: `Ctrl+V` の画像貼り付け・生 `image/*` MIME ドロップ・SVG の寸法・node backend の添付は画像（`image/*`）のみ・node の `attachment_gc` は削除しない。幅広画像のブレイクアウトは実装済み。カードのサムネイルは `Summary.thumbnail` の実画像を高さ128px・`contain` で表示する） |
| W-6 | 3-way マージ、アプリからの kind/delete 競合解決 | 未着手 |
| C-10 | 標準検索 API | 実装済み（2026-12-18）。ノードの `search` API・SQLite FTS5 n-gram 索引・メモリ上の検索セッション・App HTTPS・Rust/Android SDK。Folio（wiki-server のノードバックエンド・wiki-gui・Android）と Mote CLI/HUD/Android を接続し、アプリ側のローカル全文検索を削除した。Mote Android の検索 UI は 2026-12-19 に実装した（M-3） |
| C-11 | ノードアプリの競合解決画面 | 実装済み。ノードアプリの全画面フローと、Folio/Mote の「解決」から content_id 付きで開く入口がある |
| C-9 | 添付（画像の CAS） | 画像付きノートの native CLI 取り込み、原本保存・バックアップ復元、通常同期での双方向複製、Folio Android の画像挿入・表示、所有者向け Export を実装 |

Android 側の残り（アウトライナーのドラッグ並べ替えなど）は、上の W-9・C-9・C-10 に属する。個別の作業項目に分けるかは roadmap で決める。

## 6. 決定と実装の差

| 決定 | 実装 |
|---|---|
| D-17・D-28: GUI と Android が領域つきエディタを持つ | Android は実装済み。Desktop は Folio シェルで本文・表セル・深さ1–2の埋め込み先の編集を実装中（W-11） |
| D-30: 編集は描画しながら行う | Android のライブプレビューは実装済み。Desktop は Folio シェルが `text_editor` の `LineLook` で wiki 記法を decorate する編集面を実装中（W-11） |
| D-33: 保存をユーザーに意識させない | Android は自動保存。Desktop は Folio シェルが 800ms の自動保存と終了時の flush を実装中（W-11）。外部 Neovim は副経路 |
| D-34: 深さ2まで編集、3は読み取り専用 | Android は深さ3まで展開し、深さ4で「深すぎる」。取り込み先は深さ2まで通常のページエディタでその場編集できる |
| D-42: 競合の解決はノードアプリで行う | Android の Folio と Mote は「解決」でノードアプリの競合画面を開き、アプリ内では解決しない（C-11）。Desktop は検出して自動保存を止め、下書きレベルの2操作だけを出す。フィールド単位の解決はしない。Linux にはノードアプリの入口が無いため、Desktop からの誘導は未実装（[記録](../../records/2026-12-22-folio-desktop-conflicts.md)） |
| D-25: 検索はノードの1実装 | Folio（Desktop のノード接続・Android）と Mote CLI/HUD/Android は接続済み。アプリ側のローカル全文検索は削除した。Mote Android の検索 UI も実装済み（M-3） |
| D-43: 購読キャッシュを端末に持つ | Android は SDK の `observeCached` と保存済みの先読みで、起動時とオフラインの閲覧に使う |

## 7. 確認方法

```sh
nix develop --command cargo test -p harmion-wiki-core -p harmion-wiki-server -p harmion-wiki-lsp
nix develop --command cargo nextest run -p harmion-wiki-gui --locked

# 新シェルと編集面の実証
nix develop --command cargo run -p harmion-wiki-gui --locked
nix develop --command cargo run -p harmion-wiki-gui --locked -- --line-look-proof
nix develop --command cargo run -p harmion-wiki-gui --locked -- --snapshot /tmp/folio.png --page Folio
nix develop --command cargo run -p harmion-wiki-gui --locked -- --line-look-proof --snapshot /tmp/proof.png

# Nix パッケージ
nix build .#folio-desktop

nix develop .#android --command bash -lc \
  'cd android && gradle :folio:testDebugUnitTest :folio:assembleDebug'
```

- 2026-12-01: core 81、folio-ffi 12、server 66 + 4、SDK native 14、Android 209 が通る。Mote の APK に `libfolio_core.so` と JNA が入らないことを確認。
- 2026-12-22: `harmion-wiki-gui` は 277 passed / 1 skipped、`harmion-wiki-server` は 80 passed、`harmion-wiki-core` は 111 passed（合計 468 passed / 1 skipped、`nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server -p harmion-wiki-core --locked`）。clippy と rustfmt はクリーン。ネイティブ Wayland での起動を確認した。旧シェルが既定で、旧シェルのテストとスナップショットも通る。
- 2026-12-22: 埋め込みのリンク解除（マージ 8b9bc31、実装 22c01de）を追加。`harmion-wiki-gui` は 284 passed / 1 skipped（`nix develop --command cargo nextest run -p harmion-wiki-gui --locked`）。server 80・core 111 は変更なしで、合計 475 passed / 1 skipped。clippy と rustfmt はクリーン。
- 2026-12-22: 統合レビューの修正（マージ 24562a8・e4b79fe、コミット a7c646a・6d7444f）を追加。`harmion-wiki-gui` は 308 passed / 1 skipped、`harmion-wiki-server` 90・`harmion-wiki-core` 115・`harmion-folio-ffi` 17 で合計 222 passed / 0 skipped（`nix develop --command cargo nextest run -p harmion-wiki-server -p harmion-wiki-core -p harmion-folio-ffi --locked`）。
- 2026-12-22: W-12（マージ 9fd1870・コミット a09ac70）を追加。`harmion-wiki-gui` は 327 passed / 1 skipped（`nix develop --command cargo nextest run -p harmion-wiki-gui --locked`）。`harmion-wiki-server` 90・`harmion-wiki-core` 115・`harmion-folio-ffi` 17 で 222 passed / 0 skipped（`nix develop --command cargo nextest run -p harmion-wiki-server -p harmion-wiki-core -p harmion-folio-ffi --locked`）。
- 2026-12-23: W-12 の残制限の一部を修正（コミット 0c85941・7690b7f、テスト更新 bb5ab7a）。`anti-webui-app` 0.1.0 の vendoring で runner の最初のウィンドウ制約を解消（2ウィンドウ probe を Wayland/niri で実機確認）、`Ctrl+Shift+T` の元ウィンドウ復元、NewWindow の heading fragment、旧シェル保存は互換なしを入れた。`harmion-wiki-gui` は 330 passed / 1 skipped（`nix develop --command cargo nextest run -p harmion-wiki-gui --locked --no-fail-fast`）。server 90・core 115・ffi 17 は変更なし。
- 2026-12-23: モック更新とモック監査の修正（コミット 86cfa48・df9a5fe・71ae80c・e4f56b2）を追加。`harmion-wiki-gui` は 338 passed / 1 skipped（`nix develop --command cargo nextest run -p harmion-wiki-gui --locked --no-fail-fast`）。server は別作業の未コミット変更（`crates/protocol` 等）で現在コンパイルできず未実行（前回 90）。今回のサーバ側変更は model / store / transclude の thumbnail と workspace の attributes のみ。詳細は [記録](../../records/2026-12-23-folio-desktop-mock-audit.md)。
- 2026-12-23: 実UIフィードバックによる磨き込み（コミット eceacb3）を追加。`harmion-wiki-gui` は 340 passed / 1 skipped（`nix develop --command cargo nextest run -p harmion-wiki-gui --locked --no-fail-fast`）。server は別作業の未コミット変更（`crates/protocol` 等）で現在コンパイルできず未実行（前回 90）。今回のサーバ側変更は `model::excerpt()` のハードカット廃止のみ。詳細は [記録](../../records/2026-12-23-folio-desktop-ui-feedback.md)。
- 2026-12-24: 実UIフィードバック第2弾。埋め込みの折りたたみ4隅角丸・フォーカスキャップ背景のみ・深さ3折りたたみ・メニュー2項目、タブ矢印コントラスト、パレットの区切り線/面選択/見出し#とHレベル、カレンダーの今日テキスト/5・6週可変/ドット余白、選択ダイアログ・削除キャンセル・ライトボックスの面/濃スクリム/ボタン位置、インスペクタ素の行・テキスト日時・分統一、wiki-server `Content.created_at` と `PageInfo.created_at/updated_at` を追加。`harmion-wiki-gui` 342 passed / 1 skipped、`harmion-wiki-server` 91 passed。詳細は [記録](../../records/2026-12-24-folio-desktop-ui-feedback-2.md)。
- 2026-12-24: 実UIフィードバック第3弾。アイコンを Material Symbols Outlined から Lucide（同梱 `lucide.ttf`、ISC、`icons.rs` に45グリフ、`anti-webui-symbols-outlined` を wiki-gui から削除）へ移行。カレンダーの今日戻りを `LocateFixed` アイコンにし今月表示中は非表示。pending 添付を Option B（48px一行）、未解決の非 Interpreter 埋め込みを Option C（キャップなし36px一行）へ本実装し正本モック `attachments.elyx` / `embed.elyx` を更新。pending→画像差し替え時のスクロールアンカー補正とテストを追加。詳細は [記録](../../records/2026-12-24-folio-desktop-lucide-embeds.md)。
- 2026-12-24: 実UIフィードバック第4弾。タブ内部を左右両端揃えにして短いタイトルでも閉じる `×` を右端固定（幾何テスト追加）。カレンダーのドットは非選択/非今日では ISO 日付ページ（デイリー）の存在、今日/選択日では `accent` の今日/選択マーカー（デイリーページの有無にかかわらず）と確認・文書化。ネスト埋め込みは背景なし＋左 `[` ブラケットの Variant 1/2（通常幅・狭い窓・フォーカス例）を `drafts/nested-embed-drafts.elyx` に再作成（未実装）。詳細は [記録](../../records/2026-12-24-folio-tab-close-and-nested-variants.md)。
- 2026-12-24: 実UIフィードバック第5弾。`Ctrl+K` に検索時のみの「ホーム」コマンド（`ホーム` / `home`、`Ctrl+T` ヒント、一時ホームを開く、作成行を抑制）を追加し、`design.md` §7 を更新。ネスト埋め込みの Variant 1 改（段ごとの字下げ0px・背景なし・左 `[` ブラケット8pxピッチ・通常幅は左マージンへ逃がし、狭い窓は左24px帯のみ）とカレンダーの今日/選択/ドット分離3案を Elyx 下書きに作成（のちに案Dを採用し実装、下書きは削除）。詳細は [記録](../../records/2026-12-24-folio-palette-home-and-calendar-mocks.md)。

- 2026-12-24: カレンダー案Dを実装。パネルは `elevated`、今日=`accent` 文字＋SemiBold＋1px `accent` アウトライン、選択=`surface-hover` 面＋`text`（Regular）、今日かつ選択中は両方、ドットはデイリーノート存在日のみ `text-faint` 4px、数字は13px、選択セルの hover は選択面を保つ。正本モック `screens/calendar.elyx`・design/status を更新し、`drafts/calendar-today-indicators.elyx` を削除。あわせて `elevated` を `#23232C` に分離（slate は `#1F242C`）、ポップアップメニューへ1px `hairline` 枠、`theme()` の RGBA を named constant 化、角丸・パネル・カレンダー・アイコンボタン・文字サイズ・行高の定数化、info padding 20px、pending 角丸 `BLOCK_RADIUS`、埋め込みメニュー/タスク/折りたたみの28pxヒット領域、旧 `icon_button` の改名、未使用コードと `fixtures::excerpt` の整理、状態テキストの `text-muted` 化を実施した。詳細は [記録](../../records/2026-12-24-folio-calendar-option-d-and-audit-fixes.md)。

- 2026-12-24: ネスト埋め込み Variant 1 改を実装。解決済みページ埋め込み（深さ1〜3）のキャップ・本文から背景を外し、深さごとの字下げを廃止。展開中の階層だけ左 `[` ブラケット（2px 線＋8px 返し、8px ピッチ）を出し、通常幅はカラム左外の -24/-16/-8px、狭い窓はカラム左端に 24px 帯を取って 0/8/16px に置く。フォーカスは `CellFocus` の直接フォーカスで階層を判定し、その階層のブラケットだけを `accent` にする。キャップは 40px（深さ3は36px）、タイトル14px、本文14px・行高1.65。snippet・Interpreter・未解決・添付は現行の箱型/一行表示を維持する。正本モック `tokens/type.elyx`・`embed.elyx`・`editor.elyx`・`home.elyx`・`links.elyx`・`palette.elyx`・`inspector.elyx`・`dialogs.elyx`・`interpreter.elyx` を同期し、`drafts/nested-embed-variant1-revised.elyx` を削除した。詳細は [記録](../../records/2026-12-24-folio-nested-embed-variant1-and-mock-sync.md)。

- 2026-12-24: Interpreter（`![provider(...)]`）の通常結果表示に折りたたみを追加。`interpreter_block_view` の widget ローカルな `collapsed` シグナルで本文を即時に隠し、上キャップ左端に snippet と同じ28pxシェブロン（通常透明・ホバー時のみ `surface-hover`）を置く。折りたたみ時は上キャップの下2隅も `BLOCK_RADIUS`（10px）にして4隅を揃え、再実行と `⋯` は残す。本文のない結果・エラー・未接続・未解決・深さ4プレーンテキストにはシェブロンを出さない。正本モック `interpreter.elyx` に折りたたみ状態を追加し、`design.md` §5.5 を更新。詳細は [記録](../../records/2026-12-24-folio-interpreter-fold.md)。

- 2026-12-24: 旧シェルを削除し、Folio シェルを `wiki-gui` の既定起動にした。旧シェル専用モジュール・UI ヘルパー・旧アイコン・`app_theme()`・`display()` を削除し、`text::excerpt_of` は `source.rs`、`truncate_chars` は `folio.rs` へ移した。`neovide.rs`、LSP、`apps/wiki/nvim` は維持し、`syntax.rs` に Tree-sitter ハイライトを本実装した（同日に直接 `tree-sitter` の単一パイプラインへ一本化）。`anti-webui-markdown` は依存から外した。詳細は [記録](../../records/2026-12-24-folio-remove-legacy-shell.md)。

- 2026-12-24: コマンドパレットに「Neovim で開く」を追加。空入力・ホームタブでは出さず、`neovim` / `nvim` / `neovide` / `ネオビム` / `ネオヴィム` の完全一致で検索したときだけ、アクティブページがある場合にコマンド行を出す（当時は作成行を抑制。同日のパレット改善で完全一致ページが無ければ併記するよう変更）。実行時にタイトル下書き・本文・編集可能な埋め込みを flush してから `neovide::Manager` の既存起動／接続経路で `ContentId` を開き、成功時にパレットを閉じる。保存失敗は「保存できません」、起動失敗は「エディタを開けません」をパレット内に出して閉じない。常時ポーリングや双方向フォーカス同期は入れていない。検証は GUI 347 passed / 1 skipped、server 91 passed（合計 438 passed / 1 skipped）。詳細は [記録](../../records/2026-12-24-folio-neovim-palette-command.md)。

- 2026-12-24: コマンドパレットでコマンド語に一致しても完全一致ページが無ければ作成行「『X』を作る」を併記するよう変更し、「そのままコピー」「展開してコピー」のコピー2種を追加した。コピーは `コピー` / `copy` / `展開` / `expand` / `plain` / `markdown` 等の完全一致検索で、アクティブページがあるときだけ2行を表示する。そのままは現在のバッファを保存せずコピーし、展開はサーバの `wiki/transclude`（深さ3）の本文の内部 wiki リンクを表示名へ書き換える。完全一致ページが無ければ作成行も併記する。詳細は [記録](../../records/2026-12-24-folio-palette-create-and-copy.md)。
- 2026-12-24: 新シェルの手書き `highlight.rs` を廃止し、独立した `SyntaxPalette` と Tree-sitter ハイライトへ置き換えた（当初の二経路構成は同日に直接 `tree-sitter` の単一パイプラインへ一本化。下記）。コードブロックのプレビューは `dyn_view`、編集中のフェンスと snippet は `LineLook` で着色し、snippet の読み取り専用プレビューも `!` フェンスと `![[id]]` の両方を着色する。`design.md` §5.1 / §5.3 / §10.1 / §10.3、status、モックのコードブロック色を同期する。詳細は [記録](../../records/2026-12-24-folio-tree-sitter-syntax.md)。
- 2026-12-24: コードハイライトを直接 `tree-sitter` の単一パイプラインへ一本化し、`anti-webui` の `code` フィーチャー依存を削除した。組み込み16言語（Nix を追加）と ledger/hledger を同じ遅延コンパイル・単一 `(言語, 本文ハッシュ)` キャッシュ・`QueryCursor` 経路で扱い、`CodeTheme` 変換を廃止して capture 名を `SyntaxPalette` へ直接マップする。Nix の `let`/`in`、attrset、文字列補間、パス、コメント等のテストを追加し、Rust・ledger の既存テストとスクリーンショットで劣化なしを確認した。詳細は [記録](../../records/2026-12-24-folio-tree-sitter-unified-pipeline.md)。

## 初回 UX 指摘の状態（2026-12-01）

| 指摘 | 状態 |
|---|---|
| 本文末尾に改行を付ける | 修正済み（core `normalize_body` を保存経路で使用） |
| `wiki.template` がテンプレート ID であるべき | 修正済み（`wiki.period` = 種類、`wiki.template` = テンプレートの Content ID、`wiki.template_id` は廃止。旧 `template=daily` は読む） |
| テンプレートの既定・同梱 | 同梱しない（決定）。既定は `null`。ページメニューから `kind=template` を付与してテンプレートを作れる |
| 空行で引用・箇条書き | 修正済み（core `edits` が空行に `> ` / `- ` を挿入） |
| 普通のコードブロック | 修正済み（ツールバー + core `wrap_code_block`） |
| 「本文なし」を出さない | 修正済み |
| 複数行引用の表示 | 変更済み。連続する引用行を1本の 3dp バーとして描き、カーソル行は `>` を出す。実画面での確認は未実施 |
| ページ内のフルメニュー | 修正済み（ページ画面にも drawer） |
| 1 行目の高さ | 修正済み（見出しの `ParagraphStyle` 行高 32/28/26/24sp） |
| タイトルのタップで変更 | 修正済み（`PageHeader` のタップ） |
| frontmatter / プロパティ | 本文の `---` は解析しない（決定）。`user.*` だけを表で表示。テンプレートだけ frontmatter の `user.*` を新規ページの属性へコピーする |

### テンプレート

- 同梱テンプレートは置かない。ページメニューの「テンプレートにする」で `kind=template` を付与し、全画面で検索できるテンプレート一覧から、テンプレート名のタイトルのまま新規ページを作る。
- テンプレート本文の先頭にある `--- ... ---` だけを解析し、`user.<key>: value` を新規ページの `user.*` 属性へコピーする。通常のページ本文の frontmatter は解析しない（[template.rs](../../../crates/wiki-core/src/template.rs)）。

## core に移したもののテスト

- `cargo test -p harmion-wiki-core`: 111 tests（2026-12-22）。各モジュール（inline、edits、editor、outline、list_controls、completion、link graph、search、table、daily、properties）に直接テストがある。
- `cargo test -p harmion-folio-ffi`: 12 tests（2026-12-22）。UTF-16 変換、編集操作、アウトライン、リンクグラフのハンドル、テンプレート、表のセル置換を FFI 境界で検証する。
- `:folio:testDebugUnitTest`: 270 tests（2026-12-22）。`buildRustHost` がホスト用 `libfolio_core.so` を作り、JNA 経由で実際の UniFFI を呼ぶ。Kotlin のラッパーだけをテストしているわけではない。
- `:sdk` / `:mote` の unit test と APK build も通る。UI の見た目・IME・ジェスチャは引き続き instrumented test が必要。

### 実機フィードバック修正（2026-12-26）

- ウィンドウ: `Ctrl+Shift+N` で新しいウィンドウ（一時ホームから開始）、`Ctrl+Alt+N` で現在のタブを新しいウィンドウへ切り出す。切り出しは閉じたタブ履歴に積まず、元ウィンドウに他のタブが無ければ移動後に元ウィンドウを閉じる。保存に失敗したタブは切り出さない。
- 画像: 本文画像の通常最大高を 180〜400px（ビューポート高の半分、原寸超え禁止）に下げた。`Ctrl+V` はクリップボードに画像があれば `attachment_put` してカーソル位置に `![[id:<content_id>]]` を挿入し、画像がなければテキスト貼り付けを維持する。取得失敗はクラッシュせずトップバーに短いエラーを出す。埋め込み・添付・Interpreter のメニューは外側クリック・`Esc`・スクロール・別操作で閉じる。ホームカードは 220×220・画像帯 128px（最小96px）・`contain`・`surface-raised` 背景。
- ホーム/抜粋: サーバ `list` は `updated_at` 降順で返し、node backend の文字列 `updated_at` も解釈する。`Summary` に `updated_at` を追加し、GUI は更新順をその値で並べ、保存・作成時に更新して再整列する。`Summary.excerpt` は複数行を160文字まで連結する。ツールチップは `whitespace_nowrap`。未作成リンクカードの「未作成」ラベルを削除した。すべての新規ページ作成経路は本文空で始める。
- `Ctrl+F`: 検索欄の `Enter`/`Shift+Enter` で次/前の一致へ移動する（IME preedit 保護は維持）。プログラム選択（`EditorRef::select`）もキャレット移動としてスクロールを要求するよう `anti-webui-core` を修正し、画面外のマッチへも追従する。バーを閉じると検索語と置換語句をクリアする。

- 2026-12-30: W-13 として built-in Provider を `wiki/links` / `wiki/outline` / `wiki/transclude` に統一した（`wiki/backlinks` を廃止）。`wiki/links` は読み取り専用の `crates/wiki-core` のリンク索引から直リンク・バックリンク・2-hop を1回で返し、`include` と `limit`（1〜200、省略時50）を受け付け、上限で切れたら `partial: true` を返す。並び順は時刻に依存しない決定論的ソートで、全3種の manifest schema による厳格入力検証（未知キー・型不一致・範囲外の拒否）を入れた。Folio GUI は `![provider(args)]` を汎用引数パーサで解釈し、空・JSON オブジェクト・`key: value` 列（裸識別子と配列に対応）を扱う。`id` は未指定時のみ埋め込み先 ID を補完し、構文不正は RPC を送らず静かな `invalid_input` を表示する。非 node 構成の旧 `provider_call` は `name` を除くパース済み `input` 全体を透過する。詳細は [記録](../../records/2026-12-30-wiki-links-provider.md)。

### 検証（2026-12-30 main 合流時点）

2026-12-30 の `main` 合流時点（`955f6cb`）のベースライン。過去の検証値は上記の各日付の実行結果であり、現在値ではない。

- Rust: 1,993 passed / 1 skipped
- Android: 602 passed
- `perl scripts/check-doc-links.pl`: 995（[記録](../../records/2026-12-30-interpreter-v2-and-audit-hardening.md)）
