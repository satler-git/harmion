# Folio アプリ要件定義

状態: 要件
対象: Harmion 上で動く最初の実用アプリ「Folio」（Desktop と Android）
最終更新: 2026-12-30
正となる実装: [android/folio](../../../android/folio)、[apps/wiki-gui](../../../apps/wiki-gui)、[apps/wiki-server](../../../apps/wiki-server)、[crates/wiki-core](../../../crates/wiki-core)
関連: [実装状況](status.md) / [現時点の仕様](../../core/requirements.md) / [App API](../../core/app-api.md) / [Interpreter v2](../../../contracts/interpreter-v2.md) / [標準検索](../../core/search.md) / [Architecture](../../core/architecture.md)

この文書は v1 の要件を持つ。決定は roadmap の ID（`D-`）で参照し、いま何が動くかは [status.md](status.md) に置く。日付入りの改訂注記がある節は、注記を優先する。

## 0. 要約

- 単一所有者の個人 Folio。ページもスニペットも1つの Content（kind `wiki`）として保存し、ページ本文は Markdown、スニペットは任意の形式。
- **閲覧・検索・バックリンク・埋め込み・競合の表示は GUI シェルと Android**、**本文の編集は GUI・Android・Neovim** が担当する（D-17・D-28）。競合の解決はノードアプリで行う（D-42）。WebUI は fallback（§9）。
- 本文にはリンク `[[...]]`、取り込み `![[...]]`、解釈 `![provider/name(args)]` を書ける。解決結果は本文へ書き戻さない（§5）。
- **取り込んだドキュメントは、取り込み元のページから編集を開始できる**。編集は GUI・Android・Neovim で行い、埋め込み先の Content に保存する。コピーを作らない（§5.3）。
- **`!` 付きフェンスで明示したブロックだけを自動で snippet Content に抽出し、埋め込みとして扱う**。フェンスの preset から言語と kind を決め、通常のコードブロックはインラインのまま。文書は二重に持たず、ホストページから編集できる（§5.4）。
- 解釈は Harmion の Interpreter を呼ぶ。Folio は他の provider を呼ぶだけでなく、**自身も `wiki/links` などの Interpreter を提供する**（§5.5、§5.10）。
- v1 は GUI シェル、Android アプリ（Compose）、Desktop と Android の本文編集、任意の external Neovim（Neovide / terminal）、編集可能な埋め込み、スニペット、解釈の呼び出しと提供、検索、デイリーノート、競合の検知、エクスポート。
- v1 でやらない: 共同編集、公開サイト、WYSIWYG、過去版の閲覧UI、MCP の直接実装。
- 最大の未決: Desktop の編集面（W-11）、スナップショット（§5.7）、3-way マージ（W-6）。

## 1. 目的と成功条件

Harmion の最初の実用アプリとして、日常的に使える個人 Folio を作る。テキストを保存するだけでなく、**他のアプリの解釈を本文に埋め込み、埋め込んだ文書をその場から開いて編集できる**ことを中核に置く。編集は GUI・Android の本文エディタが担い、external Neovim は任意の副経路とする（D-17・D-28・D-51）。同時に、App API の Query・Subscribe・編集トークン・競合・権限・Interpreter を実地で検証する。

| # | 成功条件 |
|---|---|
| G1 | 日常のメモ・調査を Folio に書ける（週3日以上、1日数ページ編集） |
| G2 | 2端末の並行編集で内容が消えない。すべての候補が取得でき、手動で解決できる |
| G3 | ネットワーク断が1日続いても編集でき、復帰後に両端末の変更が残る |
| G4 | 1万ページ・本文合計50MBで、起動3秒以内、検索150ms以内、ページ表示100ms以内 |
| G5 | `wiki export` したディレクトリだけで内容が読める（Harmion なしで可搬） |
| G6 | 自動マージによる意図しない消失が0件（受け入れテストで確認） |
| G7 | 解釈の埋め込みが日常的に使える。provider の未起動・タイムアウト・エラーでページ全体が壊れない |
| G8 | Neovim 上で SKK を使って日本語編集でき、入力方式を壊さない。GUI の入力欄も IME で壊れない |
| G9 | 埋め込みの結果は本文に混入しない。ソースが常に正本で、再計算・削除ができる |
| G10 | 取り込んだページ・スニペットを、取り込み元のページから編集できる。コピーが増えない |
| G11 | `!` 付きフェンスで明示した文書だけが自動でスニペットになり、preset から言語と kind が付く。ホストページから開いて編集でき、本文が二重管理されない |
| G12 | Folio 自身が少なくとも1つの Interpreter（`wiki/links`）を提供し、他アプリから呼べる。自分の UI と同じ結果を返す |
| G13 | 解釈が v2 manifest に従って呼び出され、入力・応答の上限が明示され、無言の切り捨てや古い定義での実行をしない |
| G14 | external Neovim（Neovide / terminal）を任意の副経路として使え、1回に1つの Content を編集・保存できる。SKK を壊さない |

## 2. 利用者・環境

- 所有者1人。共有・共同編集・公開はしない。M-4 / W-3 の Android は全 Content の Read と `wiki` の Write を要求する。ライブラリ・通常検索は Wiki ページが対象。任意 Kind への ID リンクと表示の範囲は [デイリーノートの権限](daily-note.md#7-権限) に従う。
- 主端末は Linux デスクトップ。GUI シェルで開いたページをそのまま編集する（D-51）。external Neovim（Neovide または terminal）は任意の副経路として使える。Desktop の本文エディタは W-11。Android（ノード内蔵）からも同じ Content を編集する（D-17・D-28）。
- WM は niri を想定する。画面分割はアプリ内に持たず、タイル型 WM に委ねる（D-51）。Windows は現時点で対象外。
- 日本語入力は Neovim 上では **SKK**、GUI と Android の入力欄（タイトル・検索・プロパティ）は OS の IME を使う。
- Android（ノード内蔵）と Android 向け Folio も v1 の対象（D-17・D-28）。
- 同時起動は通常1〜2台。常時接続ではない。各端末のローカルノードが書込みを受理する。
- 1ページの典型は2〜20KB。保存要求全体の上限は 1MiB（本文＋属性）。
- provider（解釈の提供元）は別アプリ、別プロセス、または Folio 自身。常時起動を前提にしない。

## 3. スコープ

### 3.1 v1（Must）

- GUI シェル: 開いたページの編集、タブ、パレット、ホーム、本文下のリンク・2-hop、検索、埋め込み表示、競合の表示、設定
- Android アプリ: ホーム、一覧、検索、デイリー、プロパティ、設定
- Desktop と Android の本文エディタ: 文書1本を描画しながら編集する（D-17・D-28・D-30）
- ページ、Folioリンク、バックリンク
- ページ・見出しの取り込みと、取り込み元からの編集
- `!` 付きフェンスの自動スニペット化（preset から言語・kind を決定）と、ホストページから開いて編集
- コードスニペットの syntax highlight（`language` に応じる。未知の言語はプレーンテキスト）
- Interpreter の解釈の埋め込みと呼び出し結果の表示
- Folio 自身の Interpreter 提供（`wiki/links` / `wiki/outline` / `wiki/transclude` を Must）
- 解釈の呼び出し（manifest 駆動、`displays[]` 表示、`no_cache` 再実行、ピン留めと 409 再取得）
- 全文検索（日本語の部分一致を含む）
- 競合の検知と、ノードアプリの解決画面への誘導（D-42）
- デイリーノートの生成とセクション合成（D-7・D-36・D-41）
- オフライン起動と購読による追従
- Markdown ディレクトリへのエクスポート

### 3.2 Should

- external Neovim（Neovide / terminal）を任意の副経路として使う（Content のオープン、保存状態、競合表示）
- Neovim LSP（診断・定義・参照・補完・hover・signature help、必要に応じて semantic tokens）
- ブロック単位の取り込み、snippet の name 付け
- スニペット一覧・使用箇所・format / language / kind フィルタ
- provider 一覧と引数フォーム（schema 駆動）
- 埋め込み結果のスナップショット保存
- 他形式（Markdown / Obsidian）からのインポート
- 数式、脚注、タスクリスト
- リンク切れ・孤立ページ一覧

### 3.3 Could（v1後）

- WebUI（Android・共有・閲覧専用の fallback）
- MCP ブリッジ（別プロセス）
- グラフ表示、ベクトル検索
- Mermaid、添付画像、PDF/印刷
- 週次・月次・年次のデイリーノート
- 名前付きの解釈結果の参照（`[!name]`）
- 自動生成（決まった時刻にデイリーを作る）

### 3.4 Won't（v1ではやらない）

- 複数ユーザー、共有、公開 Web サイト
- リアルタイム共同編集、カーソル共有
- WYSIWYG エディタ
- バイナリ添付の Harmion 保存（画像だけは C-9 で導入する。§4.6）
- Cloudflare 側での全文検索（検索はノードの `search` に一本化する。C-10）
- アプリからの過去版閲覧・ゴミ箱（履歴 API がない）
- provider の自動起動・D-Bus 的な service activation（Harmion 側の将来機能）
- MCP を Folio プロセス内で実装すること
- プラグイン機構、AI 生成
- Windows 版の最適化（現時点では対象外）

## 4. データモデル

### 4.1 Content への割り当て

- 1つの Content がページ・スニペット・スナップショットのいずれか。基本 kind は `wiki`、属性の namespace は `wiki`。テンプレートは通常のページに kind `template` を足して表す（§4.1 の補足）。
- body は Markdown 本文（UTF-8、CommonMark + GFM の範囲）。リンクと埋め込みの式も body に含む。
- 再利用・解釈する非 Markdown の文書（ledger ジャーナル、コード、SQL など）は、`type=snippet` の Content として保存し、ページから埋め込む（§5.4）。小さな説明用のコードブロックは通常のフェンスとしてインラインに置ける。
- `wiki/type` でページ・スニペット・スナップショットを区別する。基本 kind は `wiki` とし、snippet はフェンス由来の追加 kind を持つ（§5.4）。
- 属性（以下 `wiki/key` は namespace `wiki` の key を表す）:

| key | 型 | 必須 | 意味 |
|---|---|---|---|
| `type` | 文字列 | ○ | `page` / `snippet` / `snapshot`。既定は `page` |
| `schema` | 整数 | ○ | スキーマ版。v1 は `1` |
| `title` | 文字列 | ○ | 表示タイトル。一意でなくてよい（§4.5）。定期ノートは期間の識別子 |
| `tags` | 文字列の配列 | - | **使わない**（D-38）。既存データは保持するが、UI・検索・タグ画面の対象にしない |
| `period` | 文字列 | - | 定期ノートの種類（`daily` / `weekly` / `monthly` / `yearly`）。[core の契約](../../core/requirements.md#35-定期ノートデイリー週次年次) |
| `template` | 文字列 | - | 生成に使ったテンプレートの Content ID。定期ノートの種類ではない。[core の契約](../../core/requirements.md#35-定期ノートデイリー週次年次) |
| `date` | 文字列 | - | 期間の識別子（`YYYY-MM-DD` など）。タイトルと同じ値にする |
| `aliases` | 文字列の配列 | - | Folioリンク解決の別名 |
| `created_at` | 整数（UTC µs） | - | ノードが read view で返す作成時刻。アプリは属性として書かない |
| `format` | 文字列 | - | snippet の preset（`hledger` / `rust` / `ledger` など、`type=snippet`） |
| `language` | 文字列 | - | シンタックスハイライト用の言語（`hledger` → `ledger`、`type=snippet`） |
| `name` | 文字列 | - | snippet の名前（`type=snippet`） |
| `filename` | 文字列 | - | snippet の元ファイル名（任意） |

- 定期ノートは `wiki.period` で種類を、`wiki.date` で期間を持ち、`wiki.template` はテンプレートの Content ID だけを表す。`wiki.template_id` は持たない。`wiki.period` が無く `wiki.template=daily` を持つ旧データは互換のため読み、新しいページには書かない。
- テンプレートは `kind=template, wiki` の Content として持つ（D-41）。通常のページとして開いて編集でき、一覧・検索にも出る。`template.name` / `template.for` はテンプレートの名前と用途を示す（[android-design.md](android-design.md#22-テンプレート)）。
- snippet の Harmion kinds は `wiki` + フェンスで指定した kind。`hledger|ledger,free` のフェンスなら kinds は `wiki`, `ledger`, `free`。kind は所属と権限の単位で、`wiki/type` はアプリ内の分類。
- `format` はフェンスの preset、`language` はシンタックスハイライト用の言語。kind は Content の kinds であり属性ではない。

- Harmion は属性の意味を解釈しない。アプリが意味と検証を持つ。
- 未知の `wiki/*` 属性と kind は保存時に落とさない。編集は変更した項目だけを送る。
- 保存要求の上限（1MiB、本文＋属性）を超えるページは作成・保存できない。エディタで事前に上限を表示する。

### 4.2 本文の構文

- 本文の構文は、解決する4つ（リンク・取り込み・解釈・条件合成）と、保存時に変換する1つ（`!` 付きフェンス）に限定する。
  - リンク `[[...]]`: 遷移。保存時に Content ID へ正規化する（§5.1）。
  - 取り込み `![[...]]`: 他ページ・見出し・ブロック・スニペットを表示時に展開する（§5.2、§5.3）。
  - 解釈 `![provider/name(args)]`: Interpreter を呼び、`displays[]`（空なら `data`）を表示する（§5.5）。
  - 条件合成 `!{{ query }}`: 条件に当たった Content を ID 順に並べる（D-36）。デイリーノートの合成に使う（[daily-note.md](daily-note.md#4-合成の指定d-36)）。
  - 埋め込みブロック（`!` 付きフェンス）: 保存時に snippet へ変換し、正規形 `preset|kinds||id` のフェンスに置換する（§5.4）。
- いずれも **body の文字列が正本**。解決結果・計算結果は body に書き戻さない。
- 解決結果はローカルキャッシュにのみ持つ。同期・エクスポートの対象外（スナップショットを除く、§5.7）。
- 未知の構文は通常のテキストとして扱い、保存で壊さない。

### 4.3 競合単位

- body、`title`、`aliases`、`type`、`format`、`language`、`name`、`template`、`date` はそれぞれ独立した競合単位になる。同じ保存でも項目ごとに解決され得る。`tags` は D-38 で使わないが、既存データが残る間は属性として保持し、競合も通常の属性と同じに扱う。
- 意味的に不可分な情報を属性へ分割しない。リンク先・埋め込み結果は body から導出し、属性に持たない。
- タイトルと本文が別端末で同時に変わると、解決後に「新しいタイトル＋古い本文」の組み合わせが生まれ得る。アプリは項目ごとに競合を表示する。

### 4.4 本文と埋め込みの関係

- ホストページの body には、取り込み先の ID と表示に必要な最小限の情報だけを持つ。
- 取り込んだ本文・文書はホストの body に複製しない。編集は取り込み先の Content に対して行う。
- したがって「ページの見た目」は複数の Content から組成される。保存・競合・エクスポートは Content 単位で扱う。

### 4.5 タイトルの一意性と重複

- タイトルは一意でなくてよい。Folioリンクの解決で複数候補があれば選択 UI を出す。ただし定期ノートはタイトルを期間の識別子（`2026-11-29` など）にし、`[[2026-11-29]]` がそのページへ解決する（[core の契約](../../core/requirements.md#35-定期ノートデイリー週次年次)）。
- オフラインの2端末が同名ページを別々に作成すると、別 Content として2ページできる。Harmion はタイトルで統合しない。
- 同期後に「同名・同別名のページ」を検出し、統合を提案する（リンクの付け替え、片方の削除、別名化）。自動統合はしない。
- 重複検出はローカル索引で行い、統合はユーザーの明示操作にする。

### 4.6 添付・画像

- 画像は添付（CAS）として持つ方針に決めた（D-20・D-22・D-27、C-9）。Content は参照だけを持ち、バイト列は SQLite の BLOB に置く。PDF は v1 の移行対象外。外部 URL の画像も引き続き使える。各 Content の原本は任意で 1 個。Folio は画像ごとに `kind=attachment` の Content を作り、原本の情報を `attachment.*` に記録する。カーソル位置（移行時は元の画像リンクの位置）にその Content の参照を挿入する。
- 理由: 保存要求全体が 1MiB 上限なので本文に base64 を入れない。端末ローカルの `assets/` は同期されないため使わない。
- 参照は通常の `![[id]]` を使い、新しい記法を作らない（[attachments.md](../../core/attachments.md)）。

### 4.7 スキーマ版

- `wiki/schema = 1` を保存し、将来の移行に使う。
- 未知の schema 版のページは読み取り専用で表示し、保存で壊さない。未知の属性は保持する。

### 4.8 一覧での扱い

- 通常のページ一覧は `type=page` のみを出す。snippet はスニペット一覧、snapshot はスナップショット一覧に分ける。
- 検索は種類を横断してよいが、結果に種類を表示する。
- バックリンクはページ・スニペットの参照関係を別々に集計する。

## 5. リンク・埋め込み・解釈

本文の埋め込みは、単なるリンクや表示用の引用ではない。ledger のジャーナル、コード、クエリなど、**他アプリが解釈する文書**を本文の一部として置き、その場から開いて編集し（編集面は GUI と Android、Neovim も任意で使える）、必要なら Interpreter で解釈させる仕組みである。

| 種類 | 記法 | 実体 | その場での編集 |
|---|---|---|---|
| リンク | `[[...]]` | 既存 Content への参照 | 遷移のみ |
| 取り込み | `![[...]]` | 既存 Content（ページ・見出し・スニペット） | 可能（§5.3） |
| 埋め込みブロック | `!` 付きフェンス | 保存時に snippet 化される新しい文書 | 可能（§5.4） |
| 解釈 | `![provider(...)]` | Interpreter の計算結果 | 不可（再実行のみ） |

### 5.1 リンク

- 本文中の `[[...]]` を Folio リンクとして扱う。
- 正規形は Content ID 参照（`[[id:<hex>|<表示名>]]`）。保存時にタイトル・別名から ID へ解決して正規化する。
  - ID 正規形の理由: タイトル変更で壊れない、同名ページを区別できる、削除・復元でも同一性が保たれる。
  - 入力は `[[タイトル]]`、`[[タイトル|表示名]]`、`[[id:...]]` を受ける。
  - 解決できない参照は未解決リンクとして保持し、新規作成を提案する。
- 表示名は表示時に現在の `title` を引く。保存時の表示名はフォールバック。
- バックリンクは本文から導出し、ローカルの索引に持つ。属性には保存しない。
- 見出しリンク `[[id:...|Title#section]]` は Should。
- 外部 URL は通常の Markdown リンク。独自スキームは本文へ埋めない（可搬性のため）。

### 5.2 取り込み（transclusion）

- ページ全体 `![[id]]`、見出し `![[id#見出し]]` を Must、ブロック `![[id#^block]]` を Should とする。
- **`![[...]]` の展開結果は Folio 構文として解釈して表示する。** リンク・Markdown・入れ子の取り込みを解決する。解釈しない生の文書は `!` 付きフェンス（§5.4）を使う。
- 表示時に現在の Read 権限で解決する。読めない場合は本文を出さず「参照不可」とだけ表示する。
- 再帰は深さ3まで。循環を検出して打ち切る。1ページあたりの展開量（文字数・件数）に上限を設ける。
- オフラインでも購読キャッシュから解決できる。キャッシュにない場合はプレースホルダを出す。
- エクスポートでは既定で展開して単体で読める形にする。参照のまま出す `--raw` も用意する（§13）。
- 文芸的プログラミングのため、`!` 付きフェンスの snippet を他ページへ埋め込める（§5.4）。ブロック参照は本文の一部を指す機能として Should のまま残すが、コードの再利用は snippet を第一とする。

### 5.3 編集可能な取り込み

> **2026-11-28 改訂**: 編集面・深さ・「ソースを開く」の3点を変更した（D-17・D-28・D-30・D-32・D-34）。以下は改訂後の記述。

- **取り込まれた Content は、取り込み元のページから編集できる**。ユーザーは「コピーを編集している」のか「元を編集している」のかを意識しない。
- 編集は埋め込み先 Content の更新として保存する。ホストページの body は変更しない。コピーを作らない。
- 編集面の目標は **GUI と Android**。描画しながら編集し、埋め込みは展開したままその場で編集する（D-30）。Android は実装済みで、Desktop は W-11。Neovim は任意の副経路で、一枚の面では編集しない（D-51）。
- **深さ2まで編集できる。深さ3は展開して読み取り専用、深さ4以上は警告を出さず通常のリンクへフォールバックする**（D-34・D-56）。開いたページでは深さが1つ減った状態で編集する。
- 埋め込みは**行全体のブロック**として扱い、区切りを回転した角括弧の上下キャップで示す。区切り自体は編集不可で、リンク解除・折りたたみなどの操作は上キャップに置く（D-35）。文中の `![[...]]` はリンクとして扱う。
- **「ソースを開く」は提供しない。** すべての編集がそこへ逃げるため（D-32）。代わりに**「リンク解除」**を提供する。現決定では Android と同じ**単純解除**とし、ページ埋め込みは `!` を外してリンクに戻し、それ以外の埋め込みは参照行（複数行フェンスはブロック全体）を削除する。解除時に「本文を残して独立した Content にする」か「参照だけを外す」かを確認する2択は将来の検討とする（独立 Content の作成・本文参照置換の意味論が未決のため）。
- 埋め込み先に Write 権限がない場合は読み取り専用。ロックを表示し、編集操作を無効にする。
- 同じ Content が1ページ内の複数箇所に埋め込まれる場合、編集バッファを共有し、編集を全箇所へ反映する。
- 外部更新が未保存の編集を上書きしない。競合は**ノードアプリの競合画面**で解決し、Folio は競合を検出した Content の自動保存を止める。下書きの扱いは明示操作（サーバの写しで置き換える／この端末の下書きで上書き）に限り、フィールド単位の解決はしない（D-42、C-11）。
- **保存はユーザーに意識させない。** 編集は自動で保存し、失敗したときだけ知らせる（D-33）。Content 単位で結果を持つが、通常は「どの Content を保存するか」をユーザーに選ばせない。まとめて確定する操作は、原子的な保存（C-8）が入ってから提供する。
- 新しいスニペットを参照する場合は、スニペットを作成してから参照を保存する。逆順で失敗した場合は孤児を検出し、再リンクを提案する。
- 埋め込み先が削除された場合はプレースホルダを出す。自動復元はしない。管理ツールでの復元を案内する。タイトル参照が解決できない場合は未作成として扱い、本文を書いたらそのタイトルのページを作って id に正規化する（2026-11-29）。
- 例: ledger のジャーナルページを `![[id]]` で取り込んだページで、ジャーナルの1行を直すと、元のジャーナルページが更新される。ホストページの body は変わらない。

### 5.4 埋め込みブロックとスニペット

- 文芸的プログラミングのため、本文中に他アプリ向けの文書（コード、ledger、query など）を埋め込める。埋め込まれた文書は、ホストページ上でそのまま編集できる（§5.3）。
- **フェンスの中身は Folio 構文として解釈しない。** Markdown も解釈しない。シンタックスハイライトだけを行う。解釈して表示したいものは `![[...]]`（§5.2）を使う。この2つで「解釈する埋め込み」と「生の文書の埋め込み」を分ける。
- **参照の正規形は `<preset>|<kinds>||<id>` のフェンスで、本文を持たない。** 編集するときは、参照先の本文をフェンス内に補完して表示する（D-31）。
- **id の有無で扱いを分ける。**
  - id が存在する Content を指す → **既存の文書の参照**。本文は参照先のもので、編集は参照先への更新になる。
  - id がない、または存在しない id を指す → **作成対象**。保存時に新しい snippet を作り、フェンスを正規形（id 付き）へ置き換える。
- 既に別の Content として保存されている文書を、別のページから参照して編集できる。普通のコードブロックを `!` で昇格させる場合も同じ形になる。
- 著者は **`!` 付きフェンス**（開きフェンスの直前に `!` を置く）で埋め込みブロックを書く。フェンス情報は `<preset>[|<kind>[,<kind>...]]`。
  - preset `ledger` だけを書くと、言語 `ledger`、kind `ledger` になる。
  - `hledger|ledger,free` と書くと、preset `hledger`、言語 `ledger`、kinds `ledger`, `free` になる。
  - preset は構文と既定 kind の組。`hledger` は言語 `ledger`、既定 kind `ledger` に解決する。
  - `|` 以降を書くと既定 kind を置き換える。`wiki` kind は常に付く。
  - 未知の preset は言語名をそのまま使い、追加 kind は付けない（`wiki` のみ）。

````text
!```hledger|ledger,free
2026-11-16 * 買い物
    支出:食費  1200 JPY
    資産:現金  -1200 JPY
```
````

- 保存時に `!` 付きフェンスを snippet Content へ抽出し、ホストの body を **正規形** `<preset>|<kinds>||<id>` の `!` 付きフェンスに置換する。本文は snippet 側だけに持つ。
  - preset と kinds は `|`、kinds と ID は `||` で区切る。kinds と ID を判別できる。
  - 例: `hledger|ledger,free||3f2a...`（先頭に `!` 付きフェンス）。
  - kinds が空の場合は `<preset>||<id>`。ID は32バイトの Content ID（16進64文字）。
  - 正規形のフェンスは本文を持たない。レンダラが snippet をインライン展開する。次回開いたときも同じ形で、Neovim で開いて編集できる。
  - preset と kinds がホストに残るため、シンタックスハイライトとアプリの所属が分かる。
- **コードスニペットの syntax highlight は Must**。`language` に応じた埋め込みコードの強調を表示し、未知の言語はプレーンテキストにフォールバックする。本文が読めなくなることはない。
- 変換後、エディタは正規形を表示し、文書はインラインでレンダリングする。1回の undo で戻せる（Should）。undo で戻した場合、作成済みの snippet は孤児として扱い、削除を提案する。
- 変換は可視で、取り消し・インラインへの戻しができる。`!` を外した場合は変換しない。
- snippet は kind `wiki` + フェンスの kinds。`wiki/type=snippet`、属性は `format`（preset）、`language`（ハイライト言語）、`name`、`filename`、`title`。
- **kind の付与には Write 権限が必要**。grant にない kind を含む変換は失敗し、元のフェンスをインラインのまま保持する。欠けている kind を表示し、grant の追加を促す。無言で kind を落とさない。
- Harmion の Write Filter は any-kind のため、`wiki` を含むだけで他の kind を付けられる可能性がある。アプリ側でも kind ごとの Write を検査し、プラットフォーム側の制約を要望する（§15）。
- snippet は「他アプリ向けの文書」であり、Folio はその意味を解釈しない。ledger の残高計算などは ledger provider の責務。
- snippet の編集はホストページから開いて行う（§5.3）。スニペット一覧、使用箇所、format / language / kind フィルタ、検索を提供する。
- snippet を他のページへ埋め込むと、元の `format`/`language` のコードブロックとして表示する。二重管理しない。
- snippet を解釈の入力として provider に渡せる（Should）。たとえば ledger 向け snippet を `ledger/balance` に渡して残高を表示する。入力の指定方法は未決（§16 Q20）。
- 正規形のフェンスの preset/kinds を変更すると、snippet の `format`/`language`/kinds を更新する（Should）。kind の追加は権限検査を行い、失敗時は元に戻す。
- snippet の body 競合は通常の本文競合と同じ。ホストのフェンスは変わらない。
- snippet を削除すると参照は壊れる。プレースホルダを出し、再リンクまたは管理ツールでの復元を案内する。
- snippet の作成・保存に失敗した場合、ホストの body は書き換えず、元のフェンスを保持する。文書を失わない。
- 変換の途中で失敗した場合、作成済みの snippet を孤児として検出し、再試行時に再利用する。重複 snippet を作らない。
- エクスポートは既定で本文をインライン展開し、単体で読める形にする。`--raw` では正規形と snippet を別々に出す（§13）。
- 1ページあたりの snippet 数・合計サイズに上限を設ける。超過時はインラインに戻し、警告する。
- 例: 家計のページに `hledger|ledger` の `!` 付きフェンスでジャーナルを書き、保存すると snippet になる。その snippet を `ledger/balance` に渡して残高を表示できる（Q20）。

### 5.5 解釈（Interpreter call）

- 構文: `![<provider-name>(<args>)]`。provider 名は登録名で、`/` を含んでよい（例: `ledger/balance`）。
- args は provider の `input_schema` に従い、空（空オブジェクト）、`{...}` の JSON オブジェクト、または `key: value` のカンマ区切り列として解釈する。`key: value` のキーは `[a-zA-Z0-9_-]+` で重複不可、値は JSON リテラル（数値・真偽・`null`・文字列・配列・オブジェクト）または裸識別子（配列要素も同様。例: `include: [backlinks, two_hop]`、`mode: strict`）で、`[]`・`{}`・文字列内のカンマは区切りにしない。任意コードは評価しない。構文不正（キーのみ、値の欠落、閉じ括弧欠落、重複キー等）は黙って無視せずパースエラーとする。
- 組み込み Wiki provider ではパース結果に `id` が無い場合だけ埋め込み先の Content ID を `id` として補い、明示的な `id` は上書きしない。パースエラー時は RPC を送らず、接続状態を失敗にせず Interpreter ブロック上に静かな `invalid_input` 表示を出す。
- `query(...)` で Harmion の Query を暗黙に組み立てる方式は v2 では行わない。必要な条件は provider の `input` として明示する。kind・属性・最終編集時刻などを `input` に変換する UI 補助は将来の Should とする。
- Folio は `interpreter-list` / `interpreter-describe` で取得した `provider_id` と `manifest_digest` をピン留めし、`provider` 名、`input`、`timeout_ms`、`no_cache`、呼び出し元採番の `invocation_id` を `interpreter-call` に渡す。Content や編集トークンを押し込まず、provider に Read 権限も渡さない。provider は登録元アプリ自身の資格情報と manifest の `reads` の範囲でデータを読む。
- 入力は 256 KiB・深さ128・要素合計32,768以下、App 本文は 320 KiB 以下。入力ストリーミングと `interpreter-call-stream` は廃止した。応答は必須の `data` と任意の `displays[]`（最大16件）で、応答全体は 32 MiB 以下。
- `displays[]` の許可 media type は `text/plain`・`text/markdown`（`text` フィールド）と `image/png`・`image/jpeg`・`image/webp`（`encoding:"base64"` の `data` と任意の `alt`）だけ。`partial` は部分結果の印、`watermark` は Provider が返す不透明な位置情報として表示に使える。
- `displays` が空なら `data` の整形 JSON をフォールバック表示する。許可外 media type はノードが 502 で拒否する。クライアントは壊れた画像や解釈できない display を呼び出し全体の失敗にせず、静かなフォールバック行にする。
- 呼び出し元は `provider_id` と `manifest_digest` を必ずピン留めする。登録が変わって 409 `interpreter_mismatch` が返った場合は `describe` を再取得し、再実行はユーザー操作で新しい digest を使って行う。
- Query のページング（32件/ページ、カーソル5分）は、購読キャッシュがある通常運用では主経路ではない。全件再取得が必要な場合の制約として §15 に記載する。
- provider の default query は存在しない。解釈の入力に snippet を明示的に含める場合は provider の `input_schema` に従う（Should）。組み込み Wiki provider の入力は対象ページ `id` と、`wiki/links` の `include`（`outgoing` / `backlinks` / `two_hop`、省略時は全部）・`limit`（1〜200、省略時50）、`wiki/transclude` の `depth`（1〜3、省略時1）で、全3種とも manifest schema で未知キー・型不一致・範囲外を拒否する。
- provider のエラーは code と message をインライン表示する。ページ全体を失敗させない。

| 状態 | 表示 |
|---|---|
| running | 実行中の表示とキャンセル操作 |
| ok | `displays[]`（または `data`）と provider 名。`partial` なら「一部」 |
| stale | 前回の結果と「古い」表示、再実行ボタン |
| unavailable | provider 未接続。起動を促す。自動起動はしない |
| mismatch | 「定義が更新されました」。再取得後の再実行を促す |
| cancelled | キャンセル済みの静かな表示。再実行できる |
| timeout / capacity | タイムアウトまたは同時実行上限。再試行 |
| provider error | code / message。詳細はログへ |
| invalid_input | 引数が不正。RPC を送らず静かな「引数が不正です」表示、再実行のみ |

- 同時実行はノード全体32件、アプリ8件、Provider ごと `min(max_concurrency, 32)`（既定8件）。Folio 側でも画面外の埋め込みを遅延実行する。
- タイムアウトは既定10秒、呼び出しごとに指定できる（100〜120,000ms）。実行中の表示は `interpreter-cancel` でキャンセルでき、キャンセル後の応答は破棄される。
- 手動の再実行は `no_cache: true` を付けて Provider 内部のメモ化を迂回する。これは Subscribe の追いつきを同期的に保証するものではない。
- 呼び出しは冪等ではない。再送で別の結果になり得ることを前提に、表示は「取得時点の結果」として扱う。

### 5.6 キャッシュと無効化

- 埋め込み結果はローカル DB にキャッシュする。キーは provider 名と `provider_id` / `manifest_digest`、正規化した args、対象ページの版、Folio のスキーマ版。
- 既定は stale-while-revalidate。ページを開くとキャッシュを即表示し、裏で再計算する。
- TTL と手動更新を用意する。埋め込み単位で再実行でき、手動再実行は `no_cache: true` を送る。
- 対象 Content の upsert / remove、provider の再登録・承認変更（digest 更新）、grant 変更で無効化する。409 `interpreter_mismatch` 後は `describe` を再取得し、新しい digest で再実行する。権限外になった内容のキャッシュは削除する。
- キャッシュは同期しない。エクスポートにも含めない。サイズ上限と LRU を持つ。
- オフラインではキャッシュがあれば stale として表示し、なければ unavailable にする。呼び出しでページ表示をブロックしない。

### 5.7 名前付き結果とスナップショット（Should / Could）

- ページ内で解釈結果に名前を付け、複数箇所から参照する `[!name]` は Could。現行は同一式のキャッシュ共有で代替する。
- 結果を Content として保存する「スナップショット」は Should。provider 名、args、入力 Content の版、取得時刻を provenance として持つ。本文とは別の Content（`type=snapshot`）とし、本文へは参照だけを書く。
- ハッシュ付きの値参照（初期構想の `[hash|today.balance]`）は、このスナップショットの同一性・監査の将来形として扱う。現行は取得時刻と provider 版の表示に留める。

### 5.8 表示・編集・エラー

- ソースは常に編集可能。レンダリングはプレビューまたは仮想行で行い、ソースを書き換えない。
- 埋め込みから「リンク解除」「再実行」「無効化（コメントアウト）」ができる（D-32）。
- 編集可能な埋め込みは、読み取り専用の埋め込みと見た目で区別する（ロック、境界、フォーカス）。
- エラーはインラインで code と短い説明を出し、詳細はログ・診断パネルへ送る。
- `displays[]` は untrusted。HTML と SVG は許可しない。`text/markdown` の HTML は無効、許可制でサニタイズし、外部リソースは読み込まない。表示内のリンクは自動で開かず、base64 ラスター画像だけをローカル表示する。
- ログに args と結果を既定で出さない（機密が含まれ得る）。

### 5.9 provider の可用性とライフサイクル

- provider の登録・承認はノードローカル。クラスタ全体で使えることを保証しない。端末ごとに「使える / 使えない」を表示する。
- 自動起動はしない。未接続なら unavailable と起動の案内を出す。D-Bus 的な service activation は Harmion の将来機能として要望する（§15）。
- Folio は `call_patterns` と（組み込み provider を提供するため）`provide_patterns` を要求する。version 3 接続 offer の `providers` に `wiki/links` / `wiki/outline` / `wiki/transclude` の manifest を含め、統合接続の承認で provider 登録も確定する。`provide_patterns` / `call_patterns` は Read/Write を含意しない。
- grant は `write:kind:wiki`、snippet で使う kind の write、`call_patterns`、`provide_patterns` を含む。Read は通常の Wiki 購読に `read:kind:wiki`、Android の任意 Kind 参照に `read:all` を使う。snippet の追加 kind は設定で許可したものだけを使う。ワイルドカード（例: `wiki/*`）は将来追加・更新される provider や名前への委譲として承認画面に明示される。
- provider の一覧・説明・入出力 schema・`reads`・`max_concurrency`・接続状態は `interpreter-list` / `interpreter-describe` から取得し、変更は `interpreter-watch` で知る。`interpreter-describe` の `manifest_digest` を呼び出しにピン留めする。
- 引数フォームを schema から生成するのは Should。現行は手書きの引数と LSP の manifest 駆動補完・Signature Help を使う。
- MCP は Folio が直接話さない。解釈の呼び出し経路は Harmion の Interpreter に一本化する。外部エージェント向けの MCP ブリッジは別プロセスで将来検討する。

### 5.10 Folio が提供する Interpreter

- Folio は解釈の消費者であるだけでなく、提供元にもなる。`provide_patterns`（既定 `wiki/*`）を持ち、version 3 接続の `providers` に manifest を含めて承認を受ける。`provide_patterns` は Read/Write を含意しない。
- provider は `wiki-server` 内の単一ループとして動き、承認済みの全 `(provider_id, manifest_digest)` を1本の `/provider/v2/connect` WebSocket で多重化して attach する。detach された名前の再登録・pending の再確認はバックオフする。ノード・購読・provider loop は共有の `RefreshGate` で資格情報を更新する。
- provider は登録元アプリ（`wiki-server`）自身の `read:kind:wiki` の範囲で、`wiki-server` が保持する Wiki の索引・スナップショットを読む。呼び出し元から渡された Content スナップショットは使わず、書き込みも行わない。manifest の `reads` は `["wiki"]` で、ノードは `Read<Filter>` の部分集合であることを検査する。
- 候補:

| 名前 | 入力 | 出力 | 優先 |
|---|---|---|---|
| `wiki/links` | `{"id": "<wiki Content ID>", "include"?: ["outgoing"\|"backlinks"\|"two_hop"], "limit"?: 1..200}` | outgoing/backlinks/two_hop の一覧（`data`）と Markdown 表示（`displays[]`）。上限超過は `partial` | Must |
| `wiki/outline` | `{"id": "<wiki Content ID>"}` | 見出し・目次（`data`）と Markdown 表示（`displays[]`） | Must |
| `wiki/transclude` | `{"id": "<wiki Content ID>", "depth": 1..3}` | 展開済み本文（`data.body`）と Markdown 表示（`displays[]`） | Must |
| `wiki/graph` | `{"id": "..."}` など | ノード・エッジ | Could |

- 現行の provider は `wiki/links`、`wiki/outline`、`wiki/transclude`（`wiki/backlinks` は廃止）。各 manifest は `contract_version: 2`、`reads: ["wiki"]`、`max_concurrency: 8` で、`default_query` と `default_timeout_ms` を持たない。全3種は manifest schema で入力を厳格検証し、未知キー・型不一致・範囲外を拒否する。`wiki/links` は `include` で `outgoing` / `backlinks` / `two_hop` の取得範囲を選び、`limit`（1〜200、省略時50）を各セクションへ適用する。セクションが上限で切られたら `truncated: true` とし、全体の `partial` を `true` にする。並び順は時刻に依存せず決定論的で、`outgoing` は対象キー順、`backlinks` はタイトル→Content ID 順、`two_hop` は重み降順→via キー→対象タイトル→対象キー順とする。リンク計算は Folio のリンク表示と同じ core の索引を使い、内部呼び出しと provider 経由の結果が一致することをテストする。provider 名の追加は grant 変更として所有者の承認が要る。
- `wiki/lint` は provider に含めない。リンク切れ・孤立ページは UI のローカル索引で計算する。
- `wiki/transclude` は対象ページと参照先（取り込み・スニペット）を `wiki-server` の索引から解決し、展開済みテキストを返す。参照の再帰は `depth` 1〜3（省略時1）とする。
- provider の登録名は承認済みで一意。同名の別 provider は所有者の `replace` と `expected_manifest_digest` を伴う承認が要る。所有者の revoke は名前の tombstone を立て、再登録を `pending` にする。
- ライフサイクルは `wiki-server` に従う。server が落ちると provider も unavailable。自動起動はしない。
- `provide_patterns` は Read/Write を含意しない。provider は自アプリの Read の範囲で索引を読み、呼び出し元の権限を代行しない。
- 他のアプリが Folio の解釈を使う例: ledger アプリが `wiki/links` で関連ページを出す、など。
- Folio 自身の UI は内部実装を既定にし、provider 経由のセルフテストを用意する（Should）。結果が一致しなければ provider の不具合として扱う。

### 5.11 初期構想との対応

| 初期構想 | 本要件での扱い |
|---|---|
| テキストのオブジェクトストレージ | Content（kind `wiki`）と body |
| 解釈の管理、Capacity | Interpreter の登録・発見と呼び出し（§5.5） |
| `![ledger/balance(query(...))]` | 解釈の埋め込み（§5.5） |
| `[hash\|today.balance]` / `[!今の資産]` | スナップショット・名前付き参照（§5.7、Should / Could） |
| コード／ledger などの文書の埋め込み、文芸的プログラミング | 埋め込みブロック（§5.4）と取り込み（§5.2） |
| `!` 付きフェンスによる自動スニペット化 | §5.4 |
| preset からの言語・kind の決定 | §5.4（`hledger` → language `ledger`、`hledger\|ledger,free` → kinds `ledger,free`） |
| Folio 自身の解釈提供 | §5.10（`wiki/links` など） |
| D-Bus 的な service activation | 現行は手動起動。Harmion への要望（§15） |
| MCP で外部連携 | 別プロセスのブリッジ。現行対象外（§5.9） |
| hledger・OCR・takusu | provider 側の責務。Folio は解釈を呼ぶだけ |
| 属性の `kind:` 接頭辞による分類 | 現行仕様の namespace / key を使う（§4.1） |
| Android の Intent / ContentProvider | 将来の OS 統合。現行対象外 |

## 6. 機能要件

> **2026-11-28 改訂**: タグ機能（属性タグ・タグ画面・タグ絞り込み）を持たない（D-38）。タグ相当は**空のページへのリンク**で行い、空ページのバックリンクをタグ一覧として使う（FR-22）。

| ID | 要件 | 優先 | 受け入れ条件 |
|---|---|---|---|
| FR-01 | GUI でページ一覧・最近更新・タイトル順を表示 | Must | 1万ページで初期表示500ms以内（キャッシュ） |
| FR-02 | GUI でページを閲覧。見出し・リスト・表・コード・引用を描画 | Must | 代表的な Markdown が崩れない |
| FR-03 | 見出しジャンプ（`Ctrl+K` の `#`）、見出しアンカー、コードハイライト | Must | 長いページで見出しへ移動できる（常設の目次を置かない） |
| FR-04 | external Neovim で Content を1つずつ編集 | Should | 100KB のページで入力が破綻しない |
| FR-05 | 自動保存（Desktop は停止後 800ms、Neovim は 1.5秒。Android は [android-design.md](android-design.md)）と明示保存（`:w`） | Must | 保存中と失敗が分かる。成功は静かに扱う |
| FR-06 | request_id による冪等保存、失敗時の再試行 | Must | 二重保存・二重作成が起きない |
| FR-07 | 編集中バッファのローカル下書きとクラッシュ復旧 | Must | 強制終了後に本文が戻る |
| FR-08 | SKK（Neovim）と IME（GUI 入力欄）を妨げない | Must | 変換が途切れず、キーマップが誤発火しない |
| FR-09 | 新規作成、タイトル変更、削除 | Must | 各操作が他項目を壊さない |
| FR-10 | Folioリンクの補完・解決・未解決リンクからの作成 | Must | `[[` で候補が出る |
| FR-11 | バックリンク一覧 | Must | 本文変更が索引へ反映される |
| FR-12 | ページ・見出しの取り込み | Must | 参照先の変更が表示に反映される |
| FR-13 | 取り込んだ Content をホストページから編集 | Must | 保存先が埋め込み先になり、コピーが増えない |
| FR-14 | 複数箇所の同一埋め込みを1つのバッファで編集 | Must | 編集が全箇所へ反映される |
| FR-15 | `!` 付きフェンスの自動スニペット化（preset から言語・kind を決定） | Must | 保存後に snippet ができ、本文が二重化しない |
| FR-16 | スニペットをホストページから開いて編集（GUI・Android・Neovim） | Must | 保存先が snippet になる |
| FR-17 | スニペット一覧・使用箇所・format / language / kind フィルタ | Should | 参照関係が分かる |
| FR-18 | 解釈の埋め込み（呼び出し・表示・再実行） | Must | provider 未起動でもページが壊れない |
| FR-19 | 埋め込み結果のキャッシュ、stale 表示、無効化 | Must | オフラインで前回結果を読める |
| FR-20 | provider 一覧と接続状態の表示 | Must | 端末ごとの可用性が分かる |
| FR-21 | 全文検索（タイトル・本文・別名・スニペット） | Must | 1万ページで150ms以内、日本語2文字語を拾う |
| FR-22 | 空ページをタグとして扱う一覧・絞り込み | Must | リンク元がそのままタグ付けされたページになる（D-38） |
| FR-23 | 起動時にキャッシュ表示、購読で追従 | Must | オフラインでも直前の内容を読める |
| FR-24 | 接続・購読・未送信・競合・埋め込みの状態表示 | Must | 状態を取り違えない |
| FR-25 | 競合の項目別表示と、ノードアプリの解決画面への誘導 | Must | 両候補が消えず、解決をアプリ内で抱え込まない（D-42・C-11） |
| FR-26 | 削除の確認と、復元は管理ツールへ誘導 | Must | 誤削除を即座に取り消せないことを明示 |
| FR-27 | Markdown ディレクトリへのエクスポート | Must | 出力だけで内容が読める。再実行が決定的 |
| FR-28 | GUI と Android に本文エディタを埋め込む | Must | 文書1本を描画しながら編集でき、Neovim は任意の副経路で使える（D-17・D-28・D-51） |
| FR-29 | ブロック参照（本文の一部を指す） | Should | コードの一部を別ページから取り込める |
| FR-30 | schema 駆動の引数フォーム | Should | provider の入力を UI で組み立てられる |
| FR-31 | 埋め込み結果のスナップショット | Should | provenance 付きで保存・参照できる |
| FR-32 | 数式、脚注、タスクリスト | Should | 代表的な記法が表示できる |
| FR-33 | リンク切れ・孤立ページ一覧 | Should | 索引から導出できる |
| FR-35 | インポート（Markdown、frontmatter） | Should | 再インポートで重複を作らない |
| FR-36 | 名前付き解釈結果の参照（`[!name]`） | Could | 同一ページ内で結果を再利用できる |
| FR-37 | `!` フェンスの preset から言語・kind を決定 | Must | `ledger` → kind `ledger`、`hledger\|ledger,free` → language `ledger` / kinds `ledger,free` |
| FR-38 | 正規形 `preset\|kinds\|\|id` の生成と、再オープン時の編集 | Must | 次回開いても同じ形で編集できる |
| FR-39 | snippet の kind 付与時の Write 権限検査 | Must | 権限不足ならインライン保持し、欠けた kind を表示する |
| FR-40 | Folio 自身の Interpreter 提供（`wiki/links` / `wiki/outline` / `wiki/transclude`） | Must | 他アプリから呼べる。UI と結果が一致する |
| FR-41 | v2 Interpreter 呼び出し（`provider_id`/`manifest_digest` ピン留め、`displays[]`、`no_cache`、キャンセル、409 `interpreter_mismatch` 再取得） | Must | 定義変更や入力・応答上限で無言に切り捨てず、静かな状態表示と再実行ができる |
| FR-42 | external Neovim（Neovide / terminal）を任意の副経路として使う | Should | 1回に1つの Content を編集・保存でき、SKK を壊さない（D-51） |
| FR-43 | provider 登録名の一意性と置換承認 | Must | 同名の別 provider を所有者が明示的に置換できる |
| FR-44 | provider のセルフテストと内部実装とのパリティ | Should | 結果の不一致を検出できる |
| FR-45 | `wiki-lsp` の起動と仮想 URI `wiki://<id>` | Should | Neovim 0.10 以降でページを開ける |
| FR-46 | LSP の diagnostics / definition / references | Should | 未解決リンク・バックリンク・参照先へ移動できる |
| FR-47 | LSP の completion / hover / signature help | Should | `[[` と `![` で候補、hover と signature help で manifest の schema が出る |
| FR-48 | LSP の code actions / document symbols / inlay hints | Could | ページ作成・snippet 化・一覧が動く |
| FR-49 | LSP 停止時の縮退 | Must | 編集・保存・検索は継続し、データを失わない |
| FR-54 | wiki 固有構文の semantic tokens（必要に応じて） | Could | canonical fence / provider / kind が強調される |
| FR-55 | コードスニペットの syntax highlight | Must | `language` に応じて強調され、未知の言語でも本文が読める |
| FR-56 | デイリーノートの生成（テンプレート、ISO 日付タイトル、`wiki.period` / `wiki.date` / `wiki.template`） | Must | 「今日のデイリー」で無ければ作られ、日付リンクが解決する（D-7・D-15・D-41） |
| FR-57 | デイリーノートのセクション合成（literal / include / collection / computed） | Must | `!{{ query }}` の結果が ID 順に出て、合成結果を保存しない（D-36・D-19） |
| FR-58 | テンプレートの変数置換（`{title}` / `{today}` / `{yesterday}` と書式） | Should | 生成時に置換し、ページには結果を保存する（D-37） |

## 7. 非機能要件

| 区分 | 要件 |
|---|---|
| 性能 | 1万ページ・50MBで、起動3秒（キャッシュ）、ページ組成100ms、検索150ms、保存応答50ms（Content 単位、ローカル）、入力遅延 p95 16ms |
| 資源 | 常駐メモリ500MB以下、索引とキャッシュを含むディスク使用量は本文の3倍以下を目標 |
| 信頼性 | 保存は Content 単位のローカル永続化の成功で確定。キャッシュ破損で本文を失わない。下書きはクラッシュ耐性を持つ。埋め込みの失敗は本文を壊さない |
| 一貫性 | 結果整合。競合は必ず表面化させ、自動で捨てない。LWW の無言適用をしない。埋め込み結果は派生データとして扱う |
| 複数 Content の保存 | C-8 が入るまでは、ホストと埋め込み先を原子的に保存しない。部分成功を明示し、失敗した Content の編集を保持する。成功した Content を巻き戻さない。C-8 では編集した全 Content を[一括保存](../../core/app-api.md#一括保存)し、拒否時は全件の下書きを保持する |
| 応答性と上限 | `interpreter-call` は入力 256 KiB・App 本文 320 KiB・応答 32 MiB の範囲で `data` と `displays[]` を返し、`partial` で部分結果を示す。無言の切り捨てをしない。`no_cache` とピン留め、409 `interpreter_mismatch` 後の再取得を扱う |
| provider 提供 | `wiki-server` の provider ループは1本の WS で複数 `provider_id` を多重化し、attach を維持する。切断時は unavailable を返し、二重登録・同名の衝突を起こさないし、共有 `RefreshGate` で資格情報を更新する |
| UI の一貫性 | external Neovim を使う場合も、同じ Content の二重バッファを作らない。保存状態と競合の表示が GUI と一致する |
| ウィンドウ | 1プロセスで複数ウィンドウを管理する。画面分割はアプリ内に持たず、タイル型 WM に委ねる（D-51・D-52） |
| UI デザイン | ダーク固定。[design.md](design.md) の刷新版（常設のクロームなし、中央カラム、左下の日付オーバーレイ、本文下のリンク・2-hop、auto-surround）。Android は [android-design.md](android-design.md) |
| 可用性 | provider の未起動・タイムアウト・容量超過・エラーでも、ページの閲覧と編集は継続できる。オフラインではキャッシュを stale 表示する |
| LSP の可用性 | LSP が無い / 落ちた場合も、プラグインの RPC で編集・保存・検索を継続する。診断と補完だけを止める |
| セキュリティ | Markdown と provider `displays[]` の HTML/SVG は許可しない。外部リソースは既定で読み込まない。トークンは wiki-server だけが持ち、URL・ログへ出さない。キャッシュと下書きは 0600 のアプリ専用領域 |
| プライバシー | テレメトリなし。外部画像は明示操作で読み込む。埋め込みの args と結果を既定でログに出さない。provider は所有者が承認したものだけ |
| アクセシビリティ | 全操作をキーボードで実行可能。Neovim のキーマップと SKK を尊重。GUI はフォーカス可視・文字拡大・スクリーンリーダーを考慮 |
| 国際化 | 日本語 UI を先に。UTF-8、IME、全角半角、NFKC 正規化。日時はローカルタイムゾーンで表示し、保存は UTC µs |
| 可搬性 | 標準 Markdown＋frontmatter で取り出せる。埋め込み式は文字列として残る。アプリ固有 DB がなくても本文は読める |
| 互換性 | App API v1 の capabilities を確認し、Interpreter 非対応・grant 不足なら埋め込みだけを無効化して起動する。未知の属性・kind を保持する |
| 保守性 | コア（データ・索引・同期・解釈）と UI を分離。IPC は版付き。UI を差し替えられる |

## 8. UI/UX 要件

参考にする体験:

- Obsidian: ローカルファイル感、バックリンク、クイックオープン、埋め込み。
- Scrapbox: フラットなページ、リンク補完、2-hop リンク、インクリメンタル検索、プロジェクトの流れ。
- 共通して、**GUI と Android は開いたその場で書く面**にする。Desktop と Android は本文を描画しながら編集する（D-17・D-28・D-30）。Desktop の本文エディタは W-11。external Neovim は任意の副経路とする（D-51）。
- UI の基準は [design.md](design.md)（Desktop）と [android-design.md](android-design.md)（Android）。旧 [wiki-ui-design.html](../../assets/source/wiki-ui-design.html) は置き換え済みで、凍結しない。
- ショートカット: `Ctrl+K` パレット、`Ctrl+I` 情報、`Ctrl+N` 新規、`Ctrl+Shift+N` 新しいウィンドウ、`Ctrl+Alt+N` 現在のタブを新しいウィンドウへ切り出す、`Ctrl+W` タブを閉じる、`Ctrl+T` 一時ホーム、`Ctrl+D` 今日のデイリー、`Ctrl+F`/`Ctrl+H` ページ内検索・置換、`Ctrl+V` クリップボード画像の貼り付け、`Ctrl+Shift+O` または `Ctrl+K` の `#` で見出しジャンプ、`Ctrl+Shift+T` 閉じたタブ、`Alt+←`/`Alt+→` 戻る/進む、`Esc` で拡大の解除と埋め込みの編集を終える。検索・置換欄では `Enter` で次の一致、`Shift+Enter` で前の一致へ移動し、バーを閉じると検索語と置換語句をクリアする。

### 8.1 GUI シェル

- 常設のクロームを持たない。画面にあるのは本文・タブ・左下の日付オーバーレイだけ。左サイドバー・常設の目次・右インスペクタ・下部ステータスバーを置かない（D-51）。
- 本文は中央カラム（800px）。幅が要る要素（表・コード・幅広の画像・`!{{ }}` の合成ブロック）だけ左右へ広げる。
- 長いページの移動は `Ctrl+K` の見出しジャンプ（`#` または `Ctrl+Shift+O`）。常設の目次を置かない代わりにする（D-54）。
- 接続状態は右上の小さな点（異常時のみ赤）で示す。タイトル下の更新日・作成日を常時表示せず、メタ情報とプロパティは `Ctrl+I` のポップアップで見る。
- 左下に日付のオーバーレイを置き、クリックでカレンダーを開いてデイリーノートへ移動する。
- ページは開いた時点で編集状態。読み面と編集ボタンを持たない（D-51）。編集単位は文書1本で、ブロック単位に本文を分けない。
- カーソルのある行は記号を淡色で出し、他の行は記号を隠して描画する。書式のツールバーを持たず、選択中に `*`・バッククォート・`~`・`[`・`(` を入力すると記号で囲む auto-surround にする（D-58）。囲んだあとは中身の選択を維持し、同じ記号の再入力で重ねて囲む（`[` は1回で `[選択]`、2回で `[[選択]]`）。
- 埋め込みは上下のキャップで示し、下端は1pxの閉じ線だけ。操作は上キャップに集める（折りたたみ・ページで開く・`⋯`）。ラベルは snippet の形式・言語のみ。深さ2まで編集可、3は読み取り専用で展開、4以上は警告せず通常のリンクへフォールバックする（D-56）。
- スニペットは元の `format` / `language` のコードブロックとして表示し、kinds・名前・使用箇所を示す。正規形のフェンス（`preset|kinds||id`）はインラインで本文を展開し、クリックで編集面に開く。次回開いたときも同じ形で復元する。
- 添付画像は本文にインラインで置く。通常表示の最大高は控えめ（360〜420px 程度、原寸は超えない）に抑え、広く見たいときはクリックで全画面拡大（`Esc` で閉じる）。幅広のものは中央カラムから左右へ広げる。挿入は `Ctrl+V`（クリップボードに画像があれば `attachment_put` して `![[id:<hex>]]` をカーソル位置へ挿入。取得失敗はクラッシュせず短いエラー通知）とドラッグ＆ドロップを主導線にする（D-57）。画像の持ち出しメニューは外側クリック・`Esc`・スクロール・別操作で閉じる。
- 新規ページは未作成リンクのクリック、未作成リンクカード、コマンドパレット、`Ctrl+N` のどの経路でも本文空で作る（`# <title>` を自動挿入しない）。
- ホームと本文下のカードは、更新順を `Summary.updated_at` の降順（同時刻はサーバ順）で並べ、カードの抜粋は最初の改行で切らず複数行を連結した情報量で表示する。未作成リンクのカードには「未作成」のラベルを出さず、タイトルの色とスタイルだけで区別する。ホームの並び替えアイコンのツールチップは 1 行で表示する。
- ホームのカード画像は十分な高さの画像領域に `contain` で全体を表示し、背景をカードに馴染ませる。
- Interpreter の結果は埋め込みと同系統の静かな枠にし、エラーと未接続も強調せず1行で示す（D-57）。
- ホーム（`Ctrl+T` の一時タブ）と本文下のリンク・2-hop 領域は、同じ全幅6列のカードグリッドにする。リンクは直リンクとバックリンクをフラットに混ぜ、2-hop は1列目をタイトル専用のアンカーカードにする（D-55）。
- `Ctrl+K` は1本のリストにし、セクション分けをしない。空入力は Frecency 順と日付のデイリー行（`Ctrl+D`）、作成は完全一致がないときだけ、設定は「設定」検索時のみ出す（D-54）。
- タブが1枚のときはタブバー・戻る/進む・`+` を描かず、高さ44pxを予約する。上端の予約領域にポインタが乗ったときだけ戻る/進むを出し、外れてから0.5秒は残す（D-52）。
- ページを開く操作は3系統。そのまま＝現在のタブ、`Ctrl`/`Cmd`＋クリック＝現在のウィンドウの裏タブ、`Shift`＋クリック＝新しいウィンドウ。中クリックは X11 のプライマリ選択の貼り付けに任せる（AntiWebUI が中押しで貼り付けるため、D-52 からの既知の逸脱）。1プロセスで複数ウィンドウを管理する（D-52）。
- 起動時は最後のウィンドウを復元し、閉じたタブとウィンドウの履歴（`Ctrl+Shift+T`）を永続化する。
- 本文の正本は `ContentId` ごとに1つの `DocumentBuffer`、表示は `ViewState`（D-53、[text-buffer.md](text-buffer.md)）。同じ `ContentId` が複数の面に開かれても、本文と編集トークンは1つ。
- 保存は自動で、失敗だけ知らせる。状態は Content ごとに出す。ホストと埋め込み先を混ぜて「保存済み」と表示しない（D-33）。
- 同名リンクの選択は候補行でページ名を繰り返さず、作成が古い順（同時刻は Content ID 昇順）に並べる（D-58）。
- タイトル・検索・プロパティなどの入力欄は OS の IME に対応する。
- 競合は 409 `revision_conflict` を構造化して検出し、項目とともに表示する。競合した Content の自動保存を止め、下書きレベルの2操作（読み直す＝サーバの写しで下書きを置き換える／この端末の下書きで上書き＝明示的にこの端末の本文を書く）だけを出す。フィールド単位のマージや解決 UI は持たず、正となる解決はノードアプリの画面で行う（D-42・C-11）。ただし Linux にはノードアプリの入口が無いため、Folio Desktop からノードアプリの競合画面へ誘導する導線は未実装（[記録](../../records/2026-12-22-folio-desktop-conflicts.md)）。
- 見た目は [design.md](design.md) の刷新版。配色は OKLCH ベースの低彩度ダーク、本文は IBM Plex Sans JP、コードは Monaspace Argon（D-59）。

### 8.2 Neovim 編集（external、任意の副経路）

- 主経路ではなく**任意の副経路**とする。GUI 内への Neovim 埋め込みは行わない（D-51）。
- 1回に1つの Content を編集する。ページ本体か、フォーカスした埋め込み先か。
- Neovim はソース（`!` 付きフェンスを含む）を編集し、埋め込みの展開表示は GUI が担う。Neovim 内での仮想行展開は Should。
- GUI で埋め込みを開くと、その Content が Neovim に開く。ホストページから離れない。
- 既存の Neovide / Neovim インスタンスに `--servername` と RPC で Content を開く。新しいウィンドウや重複バッファを増やさない。
- `buftype=acwrite`、`BufWriteCmd` で `wiki-server` に保存する。ファイルとしては保存しない。
- `:WikiOpen`、`:WikiNew`、`:WikiSave`、`:WikiTitle`、`:WikiTags`、`:WikiDelete`、`:WikiList`、`:WikiSearch`、`:WikiConflict`、`:WikiResolve`、`:WikiLspStart`。`WikiFollow` などは将来の候補。
- リンクは extmark で強調し、`<CR>` / `gd` で遷移する。`[[` でタイトル・別名を補完する。
- 検索・一覧は GUI 側を主とし、Neovim からは `:WikiSearch` で GUI の検索を開く（または picker）。
- SKK の入力方式を尊重する。インサートモードのキーを奪わない。ノーマルモードのキーマップだけを設定する。
- 保存状態・競合・埋め込みエラーを GUI と Neovim の両方に出す。
- dirty なバッファを外部更新で書き換えない。競合・更新ありを sign / statusline で示す。
- `:checkhealth wiki` で server 接続、購読、索引、provider の状態を確認できる。
- Neovim を再起動しても、最後に開いていた Content を復元する。

### 8.3 Neovim LSP（Should）

- Neovim を任意の副経路として使う場合の言語機能。GUI・Android の編集面には影響しない（D-51）。
- プラグインはバッファ・保存・コマンド・GUI 連携を担当し、言語機能は LSP に分離する。同じ機能を二重実装しない。
- `wiki-lsp` は stdio の LSP サーバー。`wiki-core` を再利用し、`wiki-server` の IPC に接続して索引・リンク解決・バックリンクと Interpreter v2 の provider カタログ（`interpreter-list` / `interpreter-describe` / `interpreter-watch`）を引く。
- 仮想ドキュメント URI は `wiki://<content-id>`。プラグインが `BufReadCmd` で開き、filetype はページなら markdown、snippet なら `language` に合わせる。LSP の document selector は scheme `wiki`。
- プラグインが `vim.lsp.start` で `wiki lsp --stdio` を起動する。LSP が無い場合もプラグインは動く。
- LSP の MVP（Should）:
  - diagnostics: 未解決リンク、壊れた埋め込み、重複タイトル、正規形フェンスの不整合、kind の Write 不足。加えて manifest に基づく未知名、必須引数不足、引数型不一致、引数構文エラー。`wiki-server` が 501 `unsupported` を返す場合は provider 診断を出さず、ローカルのフェンス・リンク診断だけを継続する。変更は `interpreter-watch` の `changed` / `reset_required` でカタログへ反映する
  - definition: `[[...]]` / `![[...]]` の参照先へ
  - references: バックリンク（`gr`）
  - completion: `[[` のタイトル・別名、`![` の manifest 駆動 provider 名と `input_schema` の引数・enum、`!` フェンスの preset、`|` の kind
  - hover: ページの抜粋、snippet の format / language / kinds、provider の title/description/reads/接続状態/schema/example
  - signature help: `![provider(` の引数で manifest の `input_schema` から引数名・型・必須/省略可・既定値・説明を出す
  - syntax highlight: コードスニペットは Must。treesitter で Markdown と埋め込みコードを強調し、未知の言語はプレーンテキストにフォールバックする。wiki 固有の `preset|kinds||id`、provider 名、kind、リンク ID は、必要に応じて LSP semantic tokens で補う（Should / Could）
- Should:
  - code actions: 未解決リンクからページ作成、選択範囲を snippet 化、埋め込み再実行、kind 追加
  - document symbols: 見出し・埋め込み
  - workspace symbols: ページ・snippet 検索
  - inlay hints: バックリンク数、埋め込みの stale / error
- Could: code lens、formatting、rename。semantic tokens は wiki 固有構文の補助として必要に応じて追加し、初期は treesitter を優先する。
- LSP が無い / 落ちた場合: バッファ編集・保存・検索はプラグインの RPC で継続する。diagnostics と補完だけ落ちる。データを失わない。
- LSP は保存・書き込みを行わない。保存はプラグインの `BufWriteCmd` → `wiki-server`。LSP は診断とナビゲーションに限定する。
- 保存後の正規形変更（`!` フェンス）は、プラグインが保存応答を適用してから LSP に `didChange` を送る。LSP からの `workspace/applyEdit` と二重適用しない。
- 新規ページは一時 URI（`wiki://new/<uuid>`）で開き、保存で Content ID の URI に切り替える。
- 対象は Neovim 0.10 以降。VS Code 等は将来。LSP はエディタ非依存なので再利用できる。

### 8.4 共通の状態表示

- 空・読込中・オフライン・保存中・保存済み・未同期・競合・埋め込みエラーを区別する。
- 失敗時は入力中の本文を失わない。再試行・コピー・下書き保存の導線を出す。
- 削除はタイトル入力または明示確認。復元できないことを説明する。

### 8.5 WebUI（fallback）

- Android の WebView、共有用の閲覧専用、環境構築なしの確認用に留める。
- v1 の主 UI にはしない。

## 9. 編集面の選択

2026-11-28 の決定（D-17・D-28・D-30）と、2026-12-21 の作り直し（D-51）:

- **GUI と Android の両方に本文エディタを持つ。** 閲覧だけの GUI にしない。
- **Android を先に実装し、Desktop が続く**（W-11）。
- **ページは開いたら編集状態**。読み面と編集ボタンを持たず、常設のクロームを置かない（D-51）。
- **Live Preview**（描画しながら編集）とし、生テキスト主体の画面にしない（D-30）。
- external Neovim は**任意の副経路**とする。主経路にせず、niri のウィンドウグループ移動・レイアウトプリセット・双方向フォーカス同期・`:WikiGoTo` の位置連携は要件から外す（D-51）。
- 保存はユーザーに意識させない（D-33）。競合は検出して表示し、解決はノードアプリの解決画面へ渡す（D-42・C-11。Linux の Desktop からの誘導は未実装）。
- 画面は [design.md](design.md)（Desktop）と [android-design.md](android-design.md)（Android）。旧 4 カラムのモックアップは基準にしない。

現状:

- 実装状況は [status.md](status.md) §3（Desktop）と §4（Android）を正とする。
- 旧「GUI 主 + external Neovim」の比較表と初期の決定ゲートは履歴として削除した。判断は roadmap の D-17・D-28・D-30・D-51 にある。

## 10. アーキテクチャ要件

```mermaid
flowchart LR
    GUI["GUI シェル（AntiWebUI）"] -->|"Unix socket JSON-RPC"| Server["wiki-server（Rust）"]
    NV["Neovim / Neovide（external）"] -->|"Unix socket JSON-RPC"| Server
    NV -->|"LSP（stdio）"| LSP["wiki-lsp（Rust）"]
    LSP -->|"IPC"| Server
    Server --> Core["wiki-core（構文・リンク・文書ブロック）"]
    Server -->|"App API（HTTP over UDS）"| Node["Harmion ノード"]
    Server -->|"provider WebSocket"| Node
    Server --> Cache["ローカルキャッシュ（SQLite）"]
    Node --> Provider["Interpreter provider（別アプリ）"]
```

- `wiki-core`（Rust）: スキーマ、Markdown 解析、リンク・埋め込みの解決、文書ブロックの解析、スニペット抽出、query 変換、リンク索引。UI・通信・保存に依存しない。
- `wiki-server`（Rust）: App API クライアント、資格情報、IPC、購読、Interpreter v2 のローカル JSON-RPC 橋渡し（list / describe / watch / call / cancel）、キャッシュ、索引、自身の provider ループ。**トークンを持つのはここだけ**。ローカルノードへの App API は HTTP over UDS を使う（Android SDK アプリのデータプレーンだけは暫定 pinned loopback HTTPS）。
- `wiki-gui`（AntiWebUI）: 1プロセス複数ウィンドウのシェル。本文エディタ（W-11）、タブ、パレット、ホーム、本文下のリンク・2-hop、埋め込み表示、競合の表示、設定。画面分割は持たず、タイル型 WM に委ねる。
- `wiki.nvim`（Lua）: バッファ、コマンド、extmark、保存。薄いクライアント。
- `wiki-lsp`（Rust）: stdio の LSP サーバー。`wiki-core` を再利用し、`wiki-server` の IPC から索引・リンク解決・バックリンクと Interpreter の provider カタログを引く。manifest 駆動の補完・Hover・Signature Help・診断を行い、501 では provider 機能だけを縮退する。保存はせず、トークンを持たない。
- external Neovim（任意の副経路）: GUI が `nvim --listen` / `--servername` で起動するか、既存の Neovide / Neovim に接続する。開く Content は server 経由で通知する。
- GUI 内への Neovim 埋め込みは行わない。external のみ。
- provider ループ: `wiki-server` がノードへ1本の `/provider/v2/connect` WebSocket を開き、承認済みの `(provider_id, manifest_digest)` を多重化して attach し、`wiki/links` などの呼び出しを処理する。provider は登録元アプリ自身の `wiki` の Read 範囲で索引を読み、明示 `input` を計算し、DB へ書き込まない。
- キャッシュ: SQLite（WAL）に購読スナップショット、下書き、埋め込み結果を持つ。検索索引は持たない（D-25）。ノード DB は直接触らない。
- IPC: Unix domain socket（0600）または stdio。既定で TCP を開かない。ピアの OS 資格情報を検査する。プロトコルは版付き JSON-RPC。
- 起動: ユーザーごとに `wiki-server` を1つ。GUI/Neovim が接続し、なければ起動する。
- 配布: `wiki` バイナリ（server / CLI）＋ GUI バイナリ＋ Neovim プラグイン。
- Android: `wiki-core` の文書モデルを Folio 専用の FFI（`crates/folio-ffi`、UniFFI）経由で使う。UI は Compose。IPC の代わりにプロセス内呼び出しにする（§15）。SDK（`crates/client-ffi`）は文書解析を持たない。

## 11. 同期・競合の要件

- 通常の購読条件は kind `wiki`。Android は任意 Kind の参照用に `read:all` を使う。snippet の追加 kind は Write 権限と設定の許可 kind に従う。
- snippet に付ける kind は、Folio の Write 権限にあるものだけ。grant と設定の許可 kind を一致させ、権限外の kind は変換を失敗させる（§5.4）。
- Folio 自身の provider 登録はノードローカル。各端末で承認が必要で、クラスタ全体の可用性を保証しない。
- 起動時はローカルキャッシュを即表示し、`subscribe` の初期スナップショットで追いつく。初期取得中の内容は仮状態として扱い、完了後に確定する。
- ノードが起動していない場合も、購読済みの Content と SDK 共通のオフラインキャッシュで読み書きを続ける（D-43）。保存はローカルに持ち、再試行できる。未保存の下書きは失わない。
- 再開カーソルを永続化する。`reset_required` では初期取得をやり直す。資格情報の失効では購読を終了し、再認可を促す。
- 保存は編集トークン + request_id。Content ごとに独立。デバウンスは Desktop 800ms・Neovim 1.5秒（Android は [android-design.md](android-design.md)）、`:w` で即時。同じ request_id の再送は同じ結果になる。
- ホストページと埋め込み先は別の Content として保存する。Folio Android は同じ保存操作に含まれる親と埋め込み先を一括保存（全却下）し、失敗した編集を保持する。Desktop の snippet 変換は W-10。
- `410 token_expired` では本文を保持したまま get し直し、新しい編集元で再保存する。古いトークンへ差し替えない。
- 保存応答が `view: null` と `view_error: "response_too_large"` でも、保存自体は成功として扱う（HTTP 200）。
- 競合は Content と項目の単位で表示し、解決はノードアプリの競合画面で行う（D-42）。Android の Folio は `get_conflicts` から取得して表示し、対象の Content を渡してノードアプリを開く（C-11）。Desktop は保存・タイトル更新の 409 で検出し、自動保存を止めて下書きレベルの2操作（読み直す／この端末の下書きで上書き）だけを出す。フィールド単位のマージや解決 UI は持たない。Linux にはノードアプリの入口が無いため、Desktop から競合画面へ誘導する導線は未実装（[記録](../../records/2026-12-22-folio-desktop-conflicts.md)）。3-way マージの共通祖先は一般アプリに公開されない。
- 解決では、確認した候補だけを `replaces` に入れる。未確認の並行更新を消さない。
- 削除と編集が競合した場合は生存側を表示し、競合として通知する。アプリからは削除競合の解決・復元ができないため、管理ツールへ誘導する。
- 同じ Content を複数の面で開ける。本文の正本は `ContentId` ごとに1つで、1つの `edit_token` 系列で直列に保存する（D-53、[text-buffer.md](text-buffer.md)）。Android は同じ Content を2つのエディタで開かない。
- 購読の upsert / remove はキャッシュとリンク索引に反映する。dirty なバッファと編集中の編集元は差し替えない。
- 埋め込みキャッシュは、入力 Content の変更・provider の再登録・grant 変更で無効化する（§5.6）。権限外になった内容のキャッシュは削除する。
- 同期後に同名ページの重複を検出して統合を提案する（§4.5）。自動では統合しない。

## 12. 検索・索引の要件

- 検索は**ノードの1実装**に寄せる（D-25・C-10）。Folio は条件を渡し、端末内に検索索引を持たない。オフラインで読むための購読キャッシュは持つが、そこから検索索引を作らない（[core/search.md](../../core/search.md#8-実装形態-1つの契約ノードの1実装)）。
- 検索対象の欄は API の `fields` で指定する。ノードは `wiki.title` を特別扱いしない。`tags` は D-38 で使わない。取り込みで展開された内容と解釈結果は既定で索引しない（重複・古い結果を避ける）。
- ページとスニペットを1回の検索で扱うため、Folio は `fields` に `wiki.title`・`wiki.aliases`・`wiki.name`・`wiki.format`・`wiki.language`・本文をこの順で明示送信し、`filter` で `kind=wiki` を渡す。スニペットでは名前・形式・言語が先に、ページではタイトル・別名が先に比較される。format / language / kind などの絞り込みは `fields` ではなく `filter` の条件で行う。
- 複数語は空白区切りの AND で、日本語の部分一致（2文字語を含む）と NFKC・大小文字の正規化、文字レベルの typo 許容に従う（[core/search.md](../../core/search.md#3-一致と順位)）。読み替え・同音異義・類義語は扱わない。
- 順位は標準検索の規則に従う。Folio は `fields` の先頭に `wiki.title` と `wiki.aliases` を置き、タイトル・別名の一致を本文より上位にする。完全な部分一致は typo 一致より上位にし、欄ごとの語数、全欄の一致回数、最終編集時刻、Content ID の順で決定的にする。結果は取得元と網羅性を含める。
- 結果は指定した欄ごとの抜粋を返し、表示に必要な文字列属性も `fields` から受け取る。一致箇所をハイライトする。
- 索引は派生データ。索引形式バージョン・行数・FTS5 設定を保存し、起動時に表・列・FTS5 設定・メタデータ・行数・FTS5 整合性の不整合や破損を検出して検索表を全再構築する。破棄しても本文は失われない。トークナイザは SQLite FTS5 の固定設定で、表記の正規化（NFKC と Unicode ケースフォールド）はノード実装が行う。旧 trigram 本文索引は使用しない。
- 購読の upsert / remove とローカル保存・同期受信を、ノードの索引への差分更新と同じトランザクションで扱う。権限変更は検索時の Read Filter で反映する。
- バックリンク、埋め込み元、スニペットの使用箇所の索引も同様に差分更新する。
- セマンティック検索は v1 では扱わない（D-44）。Interpreter の埋め込み Provider として将来検討する。

> **現状**: ノードの `search` API・SQLite FTS5 n-gram 索引・App HTTPS・Rust SDK・Android SDK は実装済み（2026-12-18、C-10）。Desktop は wiki-server（`serve --node` 必須）で Search API を使う。Android Folio のページ検索とテンプレート選択も Search API を使い、購読済みページのローカル全文検索は削除した。Query 相当のフィルター編集 UI（§24）は未実装。Mote Android の検索 UI も実装済み（2026-12-19、M-3）。

## 13. エクスポート・インポート

出力例:

```text
wiki-export/
  manifest.json
  pages/
    2026-11-22-example-title-3f2a1c9d.md
  snippets/
    ledger-example-8a1b2c3d.ledger
    rust-example-4d5e6f7a.rs
  README.md
```

- 既定は「単体で読める」出力。取り込みとスニペットを展開し、相対リンクを張る。解釈結果は再現できないため含めない。
- `--raw` は参照のまま出す。`pages/` の body は `![[...]]`、`!` 付きフェンス（正規形 `preset|kinds||id`）、`![provider(...)]` を保持し、`snippets/` に snippet を別ファイルで出す。再インポート用。
- 既定の展開出力では、snippet を `language` 付きの通常のコードブロックとしてインライン化する。kinds は本文に現れないため、必要ならコメントか frontmatter に残す（Should）。
- frontmatter: `harmion_id`、`type`、`title`、`aliases`、`created_at`、`schema`、`template`、`date`。既存データの `tags` は残っている場合だけ出す。snippet は `snippet_format`、`snippet_language`、`snippet_kinds`、`name`、`filename` も。
- snippet のファイル拡張子は `language`（または preset）から決める（`hledger` / `ledger` → `.ledger`、`rust` → `.rs`）。未知の形式は `.txt`。
- ファイル名はタイトルのスラッグ＋ID 先頭8桁。衝突は連番。ファイルシステムで使えない文字を置換する。
- `[[id:...|表示名]]` は相対パスの Markdown リンクへ変換する。解決できない参照は `[[タイトル]]` のまま残す。
- `manifest.json` に ID・パス・タイトル・種類を記録する。出力は決定的で、再実行しても差分が出ない。
- 競合中のページは既定で通常表示のみ。`--conflicts` で候補を `_conflicts/` に別途出力する（Should）。
- インポートは新規作成のみ。`harmion_id` が既存ならスキップし、上書きしない。`created_at` は `wiki/created_at` として引き継ぐ。リンクは全ページ作成後に2パスで解決する。
- `--raw` の往復で、タイトル・属性・本文・リンク・埋め込み式・スニペットが保たれることをテストする。

## 14. 受け入れ基準とテスト

| # | シナリオ | 期待 |
|---|---|---|
| AC-1 | 作成・編集・再起動・再読込 | 内容と編集トークンが正しく引き継がれる |
| AC-2 | 2端末で同じ本文を並行編集 | 両候補が残り、競合が表示され、ノードアプリの解決画面で収束する |
| AC-3 | 1時間オフラインで編集→復帰 | 両端末の変更が残る。消失・無言の上書きがない |
| AC-4 | 本文とタイトルを別端末で同時編集 | 項目ごとに競合し、片方の解決が他方を消さない |
| AC-5 | 編集トークン期限切れ（410） | 本文を保持したまま再取得して保存できる |
| AC-6 | 途中で grant 失効 | 購読が終了し、再認可を求める。権限外の内容を表示しない |
| AC-7 | 削除と編集の競合 | 生存側を表示し、競合を通知する。無言で消えない |
| AC-8 | 1万ページ・50MB | 起動・表示・検索が目標値内 |
| AC-9 | エクスポート→新ノードへインポート | 内容・リンク・属性・埋め込み・スニペットが一致する |
| AC-10 | XSS コーパス（本文と provider `displays[]`） | スクリプト・外部読み込みが実行されない。HTML/SVG は許可しない |
| AC-11 | 日本語 IME / SKK | 変換の中断・二重入力・キーマップ誤発火がない |
| AC-12 | 保存中に強制終了 | 下書きから復旧できる。二重保存がない |
| AC-13 | 解釈の成功・未接続・タイムアウト・容量超過・provider error | 各状態がインライン表示され、ページは編集可能なまま |
| AC-14 | 取り込みの循環・深さ超過・権限外 | 打ち切り・参照不可の表示。無限展開しない |
| AC-15 | provider の再登録・grant 変更 | キャッシュが無効化され、再計算される |
| AC-16 | query 構文の型エラー・不正日付 | インラインエラー。呼び出しを行わない |
| AC-17 | 同一 Content を2つの面で開く | 1つのバッファを共有し、編集が全箇所へ反映される。保存は直列化される（D-53） |
| AC-18 | dirty バッファに購読更新が届く | バッファを書き換えず、更新ありを表示する |
| AC-19 | ホストページから埋め込み先を編集 | 埋め込み先だけが更新され、ホスト body は変わらない。コピーが増えない |
| AC-20 | 同じ Content を2箇所に埋め込んで編集 | 1つのバッファで編集され、両方に反映される |
| AC-21 | 書き込み権限のない埋め込み先 | 読み取り専用になり、編集できない |
| AC-22 | `!` 付きフェンスの自動スニペット化 | snippet が作成され、ホストは正規形になる。本文が二重化しない |
| AC-23 | スニペットの編集 | snippet だけが更新され、ホスト body は変わらない |
| AC-24 | ホストとスニペットの片方の保存失敗 | 成功した側を巻き戻さず、失敗側の編集を保持して再試行できる |
| AC-25 | snippet 削除後の参照 | プレースホルダ。無言で別内容を表示しない |
| AC-26 | GUI から Neovim へ Content を開く（任意の副経路） | 埋め込みを開くとその Content が Neovim に開く |
| AC-27 | preset から言語・kind を決定 | `ledger` → language `ledger` / kind `ledger`。`hledger\|ledger,free` → language `ledger` / kinds `ledger,free` |
| AC-28 | 正規形フェンスの再オープン | `preset\|kinds\|\|id` のまま復元され、編集面で開ける |
| AC-29 | kind の Write 権限不足 | 変換を中止し、元のフェンスを保持。欠けた kind を表示する |
| AC-30 | Folio の provider 呼び出し | `wiki/links` / `wiki/outline` / `wiki/transclude` が他アプリから呼べ、UI の結果と一致する |
| AC-31 | Interpreter v2 呼び出し（入力・応答上限、`displays[]`、ピン留め、キャンセル） | 定義変更は 409 `interpreter_mismatch` で再取得後に再実行し、上限超過・未接続・タイムアウトは静かな状態表示になる。無言の切り捨てがない |
| AC-32 | provider の切断・再接続 | unavailable を返し、再接続で復帰する。二重登録しない |
| AC-33 | external Neovim の統合（任意） | 1回に1つの Content を編集・保存でき、二重バッファがない |
| AC-34 | raw エクスポート→インポート | preset / kinds / language が保たれる |

追加で、リンク・埋め込み・スニペット抽出のプロパティテスト、Markdown レンダラのファジング、2ノード実プロセスでの同期テスト、テスト用 provider を使った Interpreter 呼び出しの E2E を行う。

## 15. Harmion 本体への依存・要望

| 不足 | 影響 | 回避 |
|---|---|---|
| 複数 Content の原子的更新がない | ホストと埋め込み先を一度に保存できない | 実装済み（C-8、D-18）。受付ノード・SDK・Android Folio が一括保存を使う。Desktop の snippet 変換は W-10 |
| バイナリ保存がない | 画像・PDF を添付できない | 実装済み（C-9、D-20・D-22・D-27）。画像は SQLite BLOB の CAS に置く。PDF は対象外。外部 URL も使える |
| 共通祖先の取得が所有者専用 | 3-way マージができない | 2-way の差分を見せ、解決はノードアプリで行う（D-42） |
| 過去版の取得 API がない | 履歴・タイムトラベルができない | ローカル下書きのみ。履歴は Could |
| provider の service activation がない | 埋め込みのたびに手動起動が要る | unavailable 表示と起動案内。将来要望 |
| provider の可用性がノードローカル | 端末ごとに埋め込みの可否が違う | 端末ごとの可用性表示。クラスタ全体を保証しない |
| Interpreter はローカルノード内のみ | 遠隔 provider を呼べない | ローカル provider だけを対象にする |
| 単一応答は 32 MiB・`displays[]` は16件まで | 長い結果を一度に表示できない | ページ分割・要約は provider 側の責務。`partial` で部分結果を示し、必要なら複数回の呼び出しに分ける |
| 呼び出しが冪等でない | 再送で結果が変わり得る | 取得時点の結果として表示し、キャッシュと再実行を分ける |
| Interpreter の入力が大きい | 256 KiB・320 KiB の上限を超えると1回で渡せない | 入力を要約・分割し、複数呼び出しまたは provider の `input_schema` に沿った参照に分ける（`interpreter-call-stream` は v2 で廃止） |
| Provider の値が変わっても呼び出し元が古い定義を使う | 古い schema 前提の呼び出しが別 Provider へ届く | `provider_id` + `manifest_digest` をピン留めし、409 `interpreter_mismatch` で `describe` を再取得する。`interpreter-watch` で一覧を更新する |
| Query が32件/ページ・カーソル5分 | 全件再取得が遅く、期限切れし得る | 購読キャッシュを主経路にし、ページサイズ・期限の拡張を要望 |
| kind の any-kind 認可 | `wiki` を含むだけで他の kind を付けられる可能性 | アプリ側で kind ごとの Write を検査。プラットフォーム側の制約を要望 |
| アプリから復元・削除競合の解決ができない | ゴミ箱・Undo が作れない | 削除確認を強くし、管理ツールへ誘導 |
| アプリ向けの同期状態 API がない | 到達性の表示が限定的 | 購読状態と保存結果で表現 |
| `created_at` がない | 作成日時を Harmion から取れない | ノードの receipt / read view を使い、旧ノードでは表示しない |
| 初期の Query が Content ID 昇順のみ | 更新順のサーバーソートができない | クライアント側でソート |
| Android ノードのライフサイクル API | 起動・常駐の扱いがアプリ依存 | 実装済み（Binder + 承認 UI）。アプリは SDK の connect を使う |
| MCP の標準経路がない | 外部エージェント連携が別実装になる | v1 対象外。別プロセスのブリッジを将来検討 |

## 16. 未決事項

ローカルの論点番号は `Q` を使う（roadmap の `D-` と混同しない）。決定済みのものも経緯として残す。

| ID | 論点 | 推奨 | 状態 |
|---|---|---|---|
| Q1 | UI の分担 | GUI・Android が編集、Neovim は任意の副経路（D-17・D-28・D-51） | 決定 |
| Q2 | Neovim の統合方式 | external（Neovide / terminal）を任意の副経路として維持する。主経路にせず、GUI 内埋め込みもしない。niri のウィンドウグループ・レイアウトプリセット・双方向フォーカス同期は外す（D-51） | 決定（任意の副経路として維持。主経路にしない） |
| Q3 | スニペット化の対象 | `!` 付きフェンスのみ。通常のフェンスはインラインのまま | 決定 |
| Q4 | スニペットの表現 | kind `wiki` + フェンスの kinds、`type=snippet`、`format` / `language` | 決定 |
| Q5 | 埋め込み編集の UI | GUI 主 + external Neovim の別ウィンドウ。GUI 内編集は行わない | 撤回（D-17） |
| Q6 | 埋め込みの深さ | 深さ2まで編集可。3は読み取り専用で展開、4以上は警告せず通常のリンクへフォールバックする（D-34・D-56） | 決定（D-56 で改訂） |
| Q7 | 埋め込み構文 | `![[...]]`・`!` フェンス・`!{{ }}` の3系統（D-29・D-36） | 決定 |
| Q8 | query 構文 | `key: value` + `query(...)` の小さな宣言的構文 | 未決（daily の条件文法も含む） |
| Q9 | スナップショット | `type=snapshot` の Content として保存 | 未決 |
| Q10 | GUI ツールキット | AntiWebUI。実機（niri + fcitx5）で同梱の `markdown_editor` を動かし、Live Preview の描画と日本語 IME を確認済み（design.md §2） | 決定（AntiWebUI。実装済み・実機で確認済み） |
| Q11 | 画像・添付 | 画像は CAS に置き、Content は参照を持つ（D-20・D-22・D-27） | 決定。C-9 で手元の画像の取り込み・表示を実装する |
| Q12 | ページ階層 | フラット。ツリーは Could。タグは持たない（D-38） | 決定 |
| Q13 | リンクの正規形 | Content ID へ正規化 | 決定（実装済み） |
| Q14 | 競合 UX | ノードアプリの競合画面で解決。アプリは解決 UI を持たない（D-42・C-11） | 決定 |
| Q15 | 検索実装 | ノードの SQLite FTS5 bigram/unigram 転置索引と候補検証（索引は派生データ）。端末内の索引は持たない（D-25・D-48） | 決定（ノード実装済み、Folio と Mote Android も接続済み） |
| Q16 | 配布形態 | `wiki` バイナリ＋GUI＋Neovim プラグイン | 未決 |
| Q17 | Android UI | Compose。Desktop と同じ文書モデルを Folio 専用の UniFFI（`crates/folio-ffi`）経由で使う | 決定（実装済み） |
| Q18 | 複数 Folio | `wiki/workspace` は採らない（D-60） | 不採用 |
| Q19 | タイトル一意性 | 非一意＋曖昧解決 UI。定期ノートは期間の識別子 | 決定 |
| Q20 | snippet を解釈の入力にする方法 | `source:` 引数で snippet を指定し、Query 結果に加える | 未決 |
| Q21 | snippet の kind 付与 | フェンスの kind を付ける。Write 権限がない kind は変換を失敗させる | 方針（権限検査の詳細は未決） |
| Q22 | 正規形フェンス | `preset\|kinds\|\|id` を生成し、空本文でインライン展開する | 決定（実装済み） |
| Q23 | Folio が提供する Interpreter | `wiki/links` / `wiki/outline` / `wiki/transclude` を v2 manifest で提供する。`wiki/lint` は含めない | 決定（実装済み） |
| Q24 | 解釈呼び出しの方式 | v2 の manifest 駆動呼び出し、ピン留め、`displays[]`、`no_cache`、キャンセル。入力ストリーミングは廃止 | 決定（実装済み） |
| Q25 | kind の any-kind 認可 | アプリ側で kind ごとの Write を検査し、プラットフォームにも制約を要望 | 未決（C-7） |
| Q26 | Neovim LSP の範囲と時期 | diagnostics / definition / references / completion / hover / signature help（manifest 駆動、501 で縮退）。code actions は後 | 決定（実装済み） |
| Q27 | WM 連携の範囲 | アプリ内に画面分割を持たず、タイル型 WM に委ねる。ウィンドウグループ移動・レイアウト復元は要件から外す（D-51） | 撤回（D-51） |
| Q28 | GUI のビジュアル | [design.md](design.md) の刷新版（常設のクロームなし、中央カラム、左下の日付オーバーレイ、OKLCH 配色）。旧 4 カラムのモックアップは使わない | 置換（design.md） |
| Q29 | 読み書きの体験 | 開いたら編集状態。読み面と編集ボタンを持たず、常設のクロームを置かない（D-51） | 決定 |
| Q30 | タブとウィンドウ | 1プロセス複数ウィンドウ。3系統の開き方、1枚タブではタブバー・戻る/進む・`+` を出さず高さ44pxを予約、`Ctrl+Shift+T` の履歴を永続化（D-52） | 決定 |
| Q31 | 本文バッファ | `ContentId` ごとに1つの `DocumentBuffer`、表示は `ViewState`（D-53） | 決定 |
| Q32 | コマンドパレット | `Ctrl+K` は1本のリスト。空入力は Frecency＋デイリー行、作成は完全一致がないときだけ、設定は検索時のみ、見出しジャンプは `#` か `Ctrl+Shift+O`（D-54） | 決定 |
| Q33 | リンク・2-hop 領域 | 本文直下の全幅6列カードグリッド。直リンクとバックリンクを混在し、2-hop は1列目をタイトル専用のアンカーカードにする（D-55） | 決定 |
| Q34 | 埋め込みの見せ方 | 上下キャップと下端1pxの閉じ線。操作は上キャップに集め、深さ4以上は通常のリンクへフォールバックする（D-56） | 決定 |
| Q35 | 添付 | 画像は本文にインライン。クリックで全画面拡大、挿入は `Ctrl+V` とドラッグ＆ドロップ（D-57） | 決定 |
| Q36 | Interpreter の表示 | 埋め込みと同系統の静かな枠。エラーと未接続も強調しない（D-57） | 決定 |
| Q37 | 書式 | ツールバーを持たず auto-surround。同名リンクの候補は作成が古い順（D-58） | 決定 |
| Q38 | 配色・フォント | OKLCH ベースの低彩度ダーク。本文は IBM Plex Sans JP、コードは Monaspace Argon（D-59） | 決定 |

## 17. 到達点（履歴）

以下は設計当初のマイルストーンで、roadmap の作業 ID ではない。現在の作業は [roadmap](../../roadmap.md) を使う。番号は `MS` とし、roadmap の `M-`（Mote）と区別する。

| # | 内容 | 状態 |
|---|---|---|
| MS0 | UI スパイク: GUI 組成、埋め込み表示、external Neovide 連携（RPC / niri）、グループ移動と off の確認 | 済（AntiWebUI。design.md） |
| MS1 | 読み取り専用 GUI: Query/Subscribe、キャッシュ、リンク、取り込み | 一部（Desktop GUI。Subscribe は watch の long-poll） |
| MS2 | external Neovim の統合、保存、競合 | 済（Neovim プラグイン。位置同期は一方向） |
| MS2.5 | LSP MVP: `wiki-lsp`、仮想 URI、diagnostics / definition / references / completion / hover | 済 |
| MS3 | 編集可能な埋め込み、`!` フェンス、正規形、kinds | `!` フェンスと正規形は済。埋め込みのその場編集は Android 実装済み。Desktop は W-11 |
| MS4 | Interpreter v2: manifest 駆動の call、`displays[]`、キャッシュ、ピン留め、Folio provider | 済（Android の結果表示を除く） |
| MS5 | 検索・索引 | 済（ノードの `search` API・FTS5 n-gram 索引・Rust/Android SDK、Folio と Mote Android の接続） |
| MS6 | オフライン・エクスポート・インポート | 一部（エクスポートとキャッシュは済。取り込みは notes-import で別途行う） |
| MS7 | 仕上げ: スニペット一覧、使用箇所、設定、アクセシビリティ、UIの磨き込み | 一部（[status.md](status.md) の残り） |
| MS8 | Android ノード＋Folio アプリ | 済（[android/folio](../../../android/folio)） |

## 18. 用語

- ページ: kind `wiki` を持ち、`type=page` の Content。
- スニペット: `type=snippet` の Content。他アプリ向けの文書（コード、ledger、query など）を body に持ち、`format` / `language` で形式を示し、フェンス由来の kinds を持つ。
- preset: 埋め込みブロックのフェンス情報の先頭。言語と既定 kind の組（例: `hledger` → language `ledger`、kind `ledger`）。
- 正規形: `preset|kinds||id` を持つ `!` 付きフェンス。本文を持たず、snippet をインライン展開する。
- LSP: Language Server Protocol。`wiki-lsp` が診断・定義・参照・補完・hover・signature help を提供する。
- 仮想 URI: `wiki://<content-id>`。ファイルではない Content を LSP / Neovim の文書として扱う。
- スナップショット: `type=snapshot` の Content。解釈結果を provenance 付きで保存したもの。
- 通常値: Harmion が競合候補から選んで表示する値。アプリはこれを既定表示に使う。
- 編集トークン: 取得時の basis を固定する不透明値。保存時に置き換える版を指定する。
- 競合候補: 並行して保存された未解決の値。通常表示はその一部。
- 購読キャッシュ: Subscribe で得た Content 集合のローカル複製。編集トークンを含む。
- 取り込み: `![[...]]` で他ページ・見出し・ブロック・スニペットを表示時に展開すること。
- 解釈: `![provider(...)]` で Interpreter を呼び、その `displays[]`（空なら `data`）を表示すること。
- 埋め込み: 取り込み・埋め込みブロック・解釈の総称。ベクトル埋め込み（意味検索）とは区別する（§12）。
- provider: Interpreter の提供元。階層登録名・v2 manifest（入出力 schema、`reads`、`max_concurrency` 等）を持ち、`manifest_digest` で世代を固定する。Folio 自身も provider になる。
