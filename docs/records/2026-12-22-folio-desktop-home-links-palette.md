# Folio Desktop のホーム・本文下リンク・コマンドパレット（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[apps/wiki-server](../../apps/wiki-server)

## 1. 変更

Folio Desktop 新シェルに、ホーム（`Ctrl+T`）と本文下のリンク・2-hop 領域を c7d4b9d で、コマンドパレット（`Ctrl+K`）・日付オーバーレイ・カレンダー・`Ctrl+D` を 86c57ab で入れた。旧シェルが既定のままなのは変わらない。

### 1.1 ホーム

- `Ctrl+T` で一時タブを開く。タブの sentinel は `folio:home`（Content ID と衝突しない）。既にホームタブがあればフォーカスし、ページを開く／新規作成するとそのタブを上書きする。ホームはタブの履歴に残さない。セッション復元ではホームタブをページとして読み込まずに戻す。
- 全幅6列のカードグリッド（`folio_cards`）。カードはタイトルと抜粋を出し、画像はまだ `None`（画像パイプライン未実装）。
- ソートはアイコンのみの3ボタン（更新順・リンクが多い順・孤立ページ）。更新順はサーバ `list` の順、リンク数は `outgoing_count` と `backlinks_count` の合計、孤立は `backlinks_count == 0`。
- サーバ `list` の `Summary` に `outgoing_count` / `backlinks_count` を `Option` で追加した。`list` だけが `Some` を返し、`workspace` 等の他の payload では省略する。件数が無い旧キャッシュや検索結果は `refs` にフォールバックし、孤立扱いしない（安全側）。
- ヘッダに今日のデイリー・新規作成・コマンドパレットのアイコンを置く。

### 1.2 本文下のリンク・2-hop 領域

- 直リンクとバックリンクをフラットに重複排除する。2-hop は via ごとに1行とし、1列目をタイトル専用のアンカー（`accent-quiet` の面と左の accent ガイド）にする。子は列数-1で折り返し、折り返し行は1列目を空ける。
- 本文の最終行とのあいだにクッション（107px + 1px の HAIRLINE + 40px）と区切り線を置く。リンクが0件なら何も描かない。
- カードのクリックは通常=現在のタブ、Ctrl/Cmd=裏タブ、Shift=新ウィンドウは W-12 待ちで何もしない（本文リンクと同じ）。
- workspace のメタ（links / outline / info）を `DocumentBuffer` にキャッシュする。保存・rename 後は保存したページだけメタを更新し、他のタブは切り替え時または明示の refresh で更新する。

### 1.3 サーバのリンク件数

- `list` は1パスで非 embed リンクを解決し、送信元ごとに重複排除した outgoing と、解決先ごとの incoming を集計する。タイトル・別名のリンクも解決する。自分自身へのリンクは incoming に数えない。
- `Summary::from` は件数を `None` のままにし、`workspace` 等が0件と誤認しないようにした。

### 1.4 コマンドパレット

- `Ctrl+K` で 680px の中央パネルを開く。全画面スクリム、1本のリストでセクション分けはしない。
- 空入力は Frecency 順（先頭20件）と今日の ISO 日付のデイリー行（`Ctrl+D`）。今日のページが一覧に含まれるときはデイリー行を出さない。
- 入力ありは120msのデバウンスで `WikiSource::search` を呼ぶ。完全一致ページはローカル summaries から先頭に固定し、検索が失敗・空結果でも開ける。一致箇所は accent。
- 作成行『X』を作る（`Ctrl+Enter`）は、完全一致が無く「設定」検索でもないときだけ出す。「設定」は「設定」と検索したときだけコマンドとして表示する。
- 見出しジャンプは `#` または `Ctrl+Shift+O` で現在の本文から outline を解析し、選ぶと `line-1` を `scroll_to_line` する。
- キーボードは ↑↓/Enter/Esc/Ctrl+Enter/Ctrl+D、クリック、Ctrl/Cmd+クリックで裏タブ。モーダルは Tab/Enter/Space を抑止して背後の top bar を操作不可にし、閉じるとフォーカスを戻す。
- frecency はパレットのページ選択・作成・設定と、デイリーを開く経路（`Ctrl+D`・カレンダー・パレットのデイリー行・ホームヘッダ）で記録する。snapshot 時はメモリだけを更新し、キャッシュに書かない。

### 1.5 日付オーバーレイ・カレンダー・`Ctrl+D`

- 左下に「12月21日 (月)」形式の日付を置き、クリックで 340x362 のカレンダーを開く。月表示、前月／翌月・今日、6x7、今日の印、既存デイリーのある日の印を持つ。
- カレンダーは ←→↑↓/PageUp/PageDown/Enter/Esc で操作でき、日付クリックでその日のデイリーを開く／作る。
- `Ctrl+D` で今日のデイリーを開く／作る。
- today は利用時に再計算し、ローカル深夜のタイマーでも更新する。ローカル時刻は `time` クレート（`now_local`、失敗時は UTC）。

### 1.6 デイリーと設定の暫定

- ローカルサーバの `create_page` RPC は属性パラメータを持たず、`Content` にも attributes が無いため、`wiki.period` / `wiki.date` / `wiki.template` を設定できず、テンプレート生成も無い。ISO 日付タイトルのページを `# YYYY-MM-DD\n\n` で作る暫定実装にした。既存デイリーの探索とカレンダーの印も ISO タイトル一致のみ（[daily-note.md](../apps/folio/daily-note.md) §8 Must / FR-56 との乖離）。
- 設定コマンドは、タイトル「設定」のページを開く／作る暫定（Desktop に設定画面が無いため）。

## 2. 設計判断

- **リンク件数のサーバ集計**: ホームの並び替えと孤立判定のために、GUI が全ページの本文を解析し直さず、`list` の1パスで outgoing / incoming を件数化して送る。件数は `Option` にして、`list` 以外の payload が「0件」と誤認されないようにした。
- **ホームの sentinel と上書き**: 固定のホームタブを置かず、`folio:home` の一時タブをページ遷移で上書きする。履歴にも残さない。セッション復元ではホームタブだけをページとして読み込まない。
- **frecency**: パレットのページ選択・作成・設定とデイリーを開く操作で記録し、スナップショット実行ではキャッシュに書かない。空入力の並びは現在のページに依存させない。
- **today の更新**: 利用時に再計算し、ローカル深夜のタイマーでも signal を更新する。ローカル時刻が取れない環境では UTC にフォールバックする。
- **デイリーの暫定制約**: サーバの `create_page` と `Content` が属性を持たないため、期間・日付・テンプレートの属性を書けない。ISO タイトルを同一性の代わりにする暫定で、属性とテンプレート生成は別作業に残す。
- **設定コマンド暫定**: Desktop に設定画面が無いため、既存の「設定」ページを開く／作るだけにした。
- **20件上限とデイリー行**: 空入力は Frecency 上位20件に制限する。今日のページがその一覧に含まれるときは、同じページを2回出さないよう末尾のデイリー行を隠す（design §7 の記述との差分）。
- **IME 制限**: `KeyboardEvent` に composing フラグが無いため、IME 変換中の Enter・矢印キーをパレットが先に処理する可能性がある。
- **画像未実装**: カードの画像パイプラインが無く、カードの画像は常に `None`。アイコンとアンカーの見た目は Material Symbols の近似。

## 3. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: 175 passed / 1 skipped。
- `nix develop --command cargo nextest run -p harmion-wiki-server --locked`: 70 passed。
- `perl scripts/check-doc-links.pl`: リンク切れなし。

## 4. 残り・既知の逸脱

- ホームのカード画像は未実装。アイコンとアンカーの見た目は Material Symbols の近似。
- パレットの空入力は20件上限。今日のページが一覧にあるとデイリー行を隠す（design §7 の「末尾にデイリー行」との差分）。
- パレットは IME 変換中の Enter・矢印キーを先に処理する可能性がある。
- デイリーは `wiki.period` / `wiki.date` / `wiki.template` とテンプレート生成を持たず、ISO タイトル一致だけの暫定。設定は「設定」ページを開く暫定。
- ホームのカードや本文リンクからのページ遷移では frecency を記録しない。
- `Shift`＋クリックの新しいウィンドウは W-12 の `ViewState` 分割まで何もしない。

## 5. 参照

- 実装状況: [status.md](../apps/folio/status.md) §3
- 設計: [design.md](../apps/folio/design.md) §6・§7・§8
- デイリー: [daily-note.md](../apps/folio/daily-note.md) §8
- 計画と決定: [roadmap.md](../roadmap.md)（D-54・D-55・W-11）
