# デイリーノート — 要件

状態: 要件 / 対象: Folio（+ Mote, Ledger）
最終更新: 2026-12-31
正となる実装: [android/folio](../../../android/folio)（生成、前日/翌日移動、collection 表示）、[wiki-core](../../../crates/wiki-core)（collection の意味と順序）

その日の断片を1枚に集め、あとから読める形にする。Harmion のアプリ横断の合成点。
関連: [実装状況](status.md)、[参照表示と合成編集の整理](composition.md)、[Folio の要件](requirements.md)、[定期ノートの契約](../../core/requirements.md#35-定期ノートデイリー週次年次)。

## 1. 既存の記述（棚卸し）

デイリーノートそのものの要件は、これまでほぼ無い。

| 文書 | 箇所 | 内容 | 状態 |
|---|---|---|---|
| [Folio の要件](requirements.md#3-スコープ) | §3.1 v1 Must / FR-56・FR-57 | デイリーノートの生成とセクション合成 | 生成と M-4/W-3 の collection を含むセクション合成は実装済み |
| [Folio の要件](requirements.md#52-取り込みtransclusion) | §5.2 | 参照表示 `![[id]]`。深さ3、購読範囲で解決 | 実装済み |
| [Folio の要件](requirements.md#53-編集可能な取り込み) | §5.3 | 編集可能な取り込み | Android のページ編集と埋め込みのその場編集は実装済み |
| [Folio の要件](requirements.md#54-埋め込みブロックとスニペット) | §5.4 | `!` フェンス → snippet | 実装済み |
| [Folio の要件](requirements.md#55-解釈interpreter-call) | §5.5 | Interpreter の表示 | Desktop は実装済み。Android はマーカー表示のみ |
| [core の要件](../../core/requirements.md#35-定期ノートデイリー週次年次) | §3.5 | `wiki.period` / `wiki.date` / `wiki.template`（テンプレートの Content ID）。定期ノートは `wiki` kind | 決定済み |
| [Mote の要件](../mote/requirements.md#32-ホーム画面) | §3.2 | Inbox 型のタイムライン。恒久 KB ではなく中間 | 実装済み |
| [roadmap](../../roadmap.md) | D-7, D-15, D-19, D-36, D-41, W-3, M-4, U-1 | 決定と未決 | — |

## 2. 新しい要件（2026-11-28）

**複数の出所を自動で合成して、1枚の文書にする。**

```
<Folio のノート> | <Mote のつぶやき> | <今日の支出>
```

- 合成は自動。ページを開いたときに行う。明示の再合成も提供する。
- **合成結果は保存しない。** ページが持つのは「何を、どの順で並べるか」だけ（D-19）。
- 出所ごとに編集の規則が違う（§4）。

### 導線（デイリーノートは特別な画面ではない）

デイリーノートは**普通のページ**で、専用の画面やアプリ内の特別扱いはしない。入口だけを用意する。

- ホーム（ライブラリ）の上部と、メニューに「今日のデイリーノート」への移動を置く。
- その日のページが無ければ、テンプレートから生成する（§5）。
- 前日・翌日への移動は、ページを開いた状態で提供する（Should）。
- 生成は明示操作（ホームとメニューの「今日のデイリー」）。前日・翌日への移動は Should。テンプレートは設定で選ぶ（D-41）。


## 3. セクションの4種

デイリーノートはセクションの並びとして扱う。

| 種別 | 出所 | 表示 | 編集 |
|---|---|---|---|
| 本文（literal） | このページ自身の body | そのまま | その場で編集。ページの body に保存 |
| 取り込み（include） | 1つの Content | その本文 | その場で編集。元 Content に保存（§5.3） |
| 一覧（collection） | 条件に合う複数の Content | ID 順のリスト（並び順の指定は未決） | 読み取り専用。各項目を開いて元で編集 |
| 計算（computed） | Interpreter の結果 | 表示のみ | 再実行のみ |

上の例との対応:

- **Folio のノート** → `include`（その日に手で書いたページ）または `literal`
- **Mote のつぶやき** → `collection`（Mote で選んだ短文をまとめた Content。掲載日は `wiki.daily-ext-date`）
- **今日の支出** → `computed`（`ledger/...`）または `collection`（`kind=ledger` の当日分）

## 4. 合成の指定（D-36）

ページの body に合成指示を書く。**`!{{ query }}` を採用する。** 中身は Query と同じ条件（kind と属性）で、**当たった Content を ID 順に並べる**（決定的な順序）。

````text
# 2026-11-28

メインコンテンツ（このページ自身の本文）

!{{ kind=wiki, wiki.daily-ext-date = {today} }}

!```ledger
2026-11-28 * 昼食
    支出:食費  900 JPY
```

![ledger/balance(...)]
````

- `!{{ ... }}` は **Folio 構文として解釈する**（D-29）。中身は Markdown として描画し、リンクも解決する。
- M-4 / W-3 の初版では Kind と文字列属性の完全一致を AND で扱う。上の条件を使うかはユーザーがテンプレートで選ぶ。同じ掲載日に別のアプリが作った Wiki Content も表示できる。Mote 由来に絞る場合は Kind を `capture-copy` にする。対象 Content の本文を既存の Folio 描画で展開し、画像埋め込みも解決する。
- 一般の条件の書き方は仮。`kind=…`、`属性名 = 値`。`{today}` は**テンプレート変数**（§5）。
- 並び順は既定で **Content ID 順**。`sort=` で並び順を指定する予定だが、書式は未決（§9）。
- 1件だけを差し込むときは `![[id]]`、条件でまとめて差し込むときは `!{{ ... }}`。
- 解釈の結果は `![provider(args)]`（既存の §5.5）。`![[...]]` は Content の参照なので、この用途には使わない。
- **合成結果は保存しない**（D-19）。ページに残るのは本体の本文と、この指示だけ。

## 5. テンプレート（D-37）

日次を自動生成するため、ページのテンプレートを持つ。**テンプレートはページとして持ち、デイリー以外の用途にも使える**（D-41）。デイリーに使うテンプレートは設定で指定する。**単純な `{today}` の置換ではなく、zk のテンプレートに近い、変数と関数を持つ仕組み**を目指す。

- 置換は**生成時**に行い、結果を通常の本文として保存する（表示時に毎回展開しない。そのページは特定の日のものだから）。
- テンプレートは `template, wiki` の Content として持つ（[android-design.md](android-design.md) §22。`template.name` / `template.for`）。ページの複製ではなく、**変数を置換して新しいページを作る**。
- 生成物は `wiki.period` と `wiki.date`、テンプレートを使った場合は `wiki.template`（テンプレートの Content ID）を持つ通常のページ（[定期ノートの契約](../../core/requirements.md#35-定期ノートデイリー週次年次)）。

変数と関数の候補（zk の `{{title}}` / `{{format-date now "%Y-%m-%d"}}` 相当）:

| 種類 | 例 |
|---|---|
| 変数 | `{today}` `{yesterday}` `{now}` `{title}` `{week}` `{month}` `{year}` |
| 関数 | 日付の整形（`{today: "%Y-%m-%d"}` など）、slug 化、タイトルからのリンク生成 |

**記法の衝突は解消済み。** テンプレート変数は単一の `{変数|フィルタ}`、合成は二重の `!{{ }}` なので区別できる（[android-design.md](android-design.md) §25、2026-11-29）。

未決:

- 変数・関数の範囲（どこまで組めるか。条件分岐や繰り返しは入れるか）。
- 週次・月次・プロジェクト別のテンプレートをどう切り替えるか。

記法（単一 `{}`）と置き場所（`template, wiki` の Content）は決定済み（[android-design.md](android-design.md) §22・§25）。

実装（[daily.rs](../../../crates/wiki-core/src/daily.rs)）: 変数は `today` / `yesterday` / `tomorrow` / `now` / `title` / `week`（`YYYY-Www`）/ `month`（`YYYY-MM`）/ `year`、フィルタは strftime の `%Y %m %d %H %M %S %j %a %A %b %B`・`%%` と `title|slug`。`today` / `yesterday` / `tomorrow` の既定は `%Y-%m-%d`、`now` は `%Y-%m-%d %H:%M:%S`。未知の変数は残し、不正な指定子は既定フォーマットへフォールバックする（厳格な `render_template_checked` / `validate_template` は生成を止める）。コードフェンス・インラインコード内は置換せず、`\{` はリテラル。デイリー属性は `wiki.period=daily` と `wiki.date`、テンプレート使用時は `wiki.template`（Content ID）。旧 `wiki.template=daily` は読み、属性の無い ISO タイトルページは検索の後方互換フォールバックで扱う（別日の `wiki.date` を持つページはタイトル一致でも再利用しない）。

実装（[collection.rs](../../../crates/wiki-core/src/collection.rs)）: `!{{ query }}` は `kind=<kind>` と `<namespace>.<key>=<値>` の完全一致をカンマ区切り AND で評価し、Content ID 昇順・重複除去・祖先（自己・循環）除外、表示上限 100 件。本文は購読済み summaries の kind・属性だけで候補を選び、一致項目の本文は前読み時に既存バッファまたは `workspace` から読んでキャッシュする。構文エラーは `terms = None` として静かなエラー行、0件・読み込み不能・深さ4以上も静かに表示する。Desktop は結果を Variant 1 の読み取り専用項目として描き、条件行にカーソルがある間はソース編集する。一般の比較条件と `sort=` は未決のまま未実装。

## 6. 更新と保存

- ページを開いたとき合成する。明示の再合成を持つ。
- 合成結果は保存しない。Export は展開して出す（§5.2 の既定と同じ）。
- **literal 部分だけがページの body。** include・collection・computed は指示だけが残る。
- include の編集は元 Content への保存（§5.3）。collection の項目は元で編集する。
- 合成の失敗は**セクション単位**で表示し、ページ全体を落とさない（§5.5 のエラー方針と同じ）。
- 部品の外部更新は、dirty な編集を上書きしない（§5.3）。

## 7. 権限

- M-4 / W-3 の Folio Android は全 Content の Read と `wiki` の Write を要求する。ライブラリと通常検索は `wiki` を対象にする。ID リンクは任意の Kind を取得でき、`wiki` を持たない元 capture は汎用の読み取り専用ビューで本文を表示する。写真は集約本文の画像埋め込みから表示する。`capture.photo_id` の解釈は Mote が担当する。
- `computed` は provider の Call。
- `include` は対象の Read。編集するなら Write。
- 権限がないセクションは「参照不可」と表示し、他のセクションは出す（§5.2 と同じ）。

## 8. 要件

### Must

- `wiki.period=daily` と `wiki.date` を持つページをデイリーノートとして扱う。`wiki.period` が無く `wiki.template=daily` を持つ旧ページも同じに扱う。
- 1ページに literal / include / collection / computed を混在できる。
- 開いたときに合成して表示する。**合成結果を保存しない。**
- セクション単位で失敗を表示する（他セクションは表示する）。
- 日付リンク `[[2026-11-28]]` がそのページに解決する（タイトル＝期間の識別子）。

### Should

- 前日・翌日への移動。
- collection の絞り込み（当日の全件 / 印を付けたものだけ）。
- 再合成のショートカット。
- Export で合成を展開する。

### Could

- テンプレート（週次・月次・プロジェクト別）。
- 自動生成（毎日決まった時刻にページを作る）。
- Ledger 由来の computed セクション（「今日の支出」）。

## 9. 未決

| # | 論点 | 選択肢 |
|---|---|---|
| 1 | 並び順の指定 | `sort=` の書式（属性名のみか、方向を含むか） |
| 2 | collection の既定 | M-4 はユーザーのテンプレートで指定（解決済み、§4） |
| 3 | 合成の実行場所 | Folio のクライアント（[composition.md](composition.md) §7 の方針）/ Interpreter（`wiki/compose`） / 両方 |
| 4 | セクションの順序 | テンプレートが決める / 本文で手で並べる |
| 5 | 「今日の支出」の出所 | Ledger は未実装。hledger の provider か、`kind=ledger` の一覧か |
| 6 | 自動生成を v1 に入れるか | まず「開けば合成される」だけ / ページ自体も自動で作る |
| 8 | セクションの粒度 | 1セクション1出所 / 1セクションに複数の collection を許す |
| 12 | 生成と移動の関係 | 移動時に無ければ作る / 生成は明示操作だけにする |

解決済み: オフラインは購読キャッシュで読み書きする（D-43、#7）。テンプレートの置き場所・変数と関数・記法は [android-design.md](android-design.md) §22・§25（#9–11）。テンプレートは設定で既定を選び、ドロワーの「テンプレートから作る」からも作れる（#13–14）。

## 10. アプリの分担

| アプリ | 役割 |
|---|---|
| Mote | Inbox の短文を選別し、掲載日付きの集約 Content を作る |
| Folio | 合成して見せる。literal と include を編集する |
| Ledger（未着手） | 支出を Content として書く。集計を provider で出す |

## 11. 設定（`harmion-settings`）

共通仕様の正本は [設定 Content と論理日](../../core/settings.md)。Folio は次のスキーマを読む。

- 設定は kind `harmion-settings` の Content に置く。`wiki` kind を含めない。
- 旧 `folio-settings` Content と旧 `user.*` 属性は読まない。移行・フォールバックは持たない。

| 属性キー | 形式 | 用途 |
|---|---|---|
| `harmion.timezone` | IANA タイムゾーン ID（例: `Asia/Tokyo`） | 論理日とローカル時刻。未設定・不正時はシステムローカル TZ、取得不可なら UTC |
| `harmion.day-start` | `HH:MM`（ゼロ埋め、`00:00`〜`11:59`） | 1 日の開始時刻。未設定・不正時は `00:00` |
| `folio.daily-template` | 非空文字列（Template Content ID） | デイリーノート生成のテンプレート |
| `folio.new-page-template` | 非空文字列（Template Content ID） | 新規ページ生成のテンプレート |
| `folio.home-sort` | 非空文字列 | ホームの既定の並び順 |

`harmion.day-start` は厳格にパースし、`4:00`・`12:00`・`24:00`・`04:60`・負数を拒否する。`00:00` と `11:59` は受け付ける。

複数の `harmion-settings` Content があるときは `updated_at` 降順・Content ID 昇順に並べ、**キーごとに先頭から最初の有効な非空値を採用する（キー単位マージ）**。空・不正な値はそのキーだけ次の候補へ送り、別のキーは独立に解決する。

論理日は、UTC マイクロ秒を `harmion.timezone` の壁時計に変換し、`(hour, minute)` が `harmion.day-start` より前なら前日、それ以降なら当日として `YYYY-MM-DD` で表す（例: `04:30` 設定時は `04:29` が前日、`04:30` が当日）。`{now}` はローカルの `YYYY-MM-DD HH:MM:SS`、Mote の転送ラベルはローカルの `HH:mm` を使う。次の `day-start` 境界までの待機ミリ秒は DST のギャップではギャップを終える遷移の瞬間、重複では `now` より後の次の出現を境界とし、常に正の値を返す。
