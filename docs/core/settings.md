# 設定 Content と論理日 — 共通仕様

状態: 設計 / 対象: Harmion 全体（`harmion-settings` のスキーマと時刻計算）
最終更新: 2027-01-01
正となる実装: [crates/settings](../../crates/settings)（Rust）、[HarmionSettings.kt](../../android/sdk/src/main/java/org/harmion/sdk/HarmionSettings.kt)（Android）

Harmion 全体の設定を一つの kind に集約し、タイムゾーンと 1 日の開始時刻から論理日を決定論的に計算する。Rust と Android の双方が同じ規則を共有する。

## 1. 設定 Content

- 設定は kind `harmion-settings` の Content に置く。`wiki` kind を含めない。
- 設定 Content は `harmion.*` と `folio.*` の属性だけを使う。
- 旧 `folio-settings` Content や旧 `user.*` 属性は読まない。移行コードやフォールバックは持たない。既存ノードの旧設定は手動で削除し、作り直す。

## 2. 属性スキーマ

| 属性キー | 形式 | 意味 |
|---|---|---|
| `harmion.timezone` | IANA タイムゾーン ID（例: `Asia/Tokyo`） | 論理日とローカル時刻の計算に使うタイムゾーン。未設定・不正時はシステムローカル TZ、取得できなければ UTC にフォールバックする |
| `harmion.day-start` | ゼロ埋め 24 時間表記の `HH:MM`、`00:00`〜`11:59` | 1 日の開始時刻。未設定・不正時は `00:00` として扱う |
| `folio.daily-template` | 非空文字列（Template Content ID） | デイリーノート生成に使うテンプレート |
| `folio.new-page-template` | 非空文字列（Template Content ID） | 新規ページ生成に使うテンプレート |
| `folio.home-sort` | 非空文字列 | Folio ホームの既定の並び順。値の解釈は Folio が行う |

`harmion.day-start` のパースは厳格で、前後の空白を除く前の文字列自体を検証する。`4:00`、`12:00`、`24:00`、`04:60`、負数は拒否し、`00:00` と `11:59` は受け付ける。設定解決では各属性値を前後に空白を除いてから扱い、空になった値は未設定として扱う。

## 3. 決定論的解決規則

複数の `harmion-settings` Content が存在する場合、次の順で候補を並べる。

1. `updated_at` の降順（UTC Unix マイクロ秒、通常表示に選ばれた項目版の最大値）
2. `updated_at` が同じなら Content ID の昇順（文字列としての辞書順）

並べた候補の先頭から見て、**属性キーごとに最初の有効な非空値を採用する（キー単位マージ）**。

- 高い優先度の Content に値があっても、空・スキーマ違反ならそのキーは飛ばし、次の候補にフォールバックする。
- ある Content が `harmion.timezone` を提供し、別の Content が `harmion.day-start` を提供する、という組み合わせを許す。
- スキーマに無い属性キーは無視する。
- 解決結果が未設定の `harmion.day-start` は `00:00`、未設定・不正の `harmion.timezone` はシステムローカル TZ（取得不可なら UTC）として扱う。

この規則を実装する純粋関数は Rust の `harmion_settings::resolve_settings` と Android の `resolveSettings` にある。

## 4. 論理日とローカル時刻

UTC マイクロ秒の瞬間 `instant_micros` を `harmion.timezone` の壁時計日時に変換する。壁時計の `(hour, minute)` が `harmion.day-start` の `(hour, minute)` より前なら前日のカレンダー日付、そうでなければ当日のカレンダー日付を論理日とする。表記は `YYYY-MM-DD`。秒以下は比較に含めず、`(hour, minute)` だけで判定する。

例: `day-start = 04:30` のとき、ローカル `04:29` は前日、`04:30` は当日。`00:00` のときは常にそのローカル日付当日。

同じタイムゾーン規則から次も計算する。

| 関数 | 結果 |
|---|---|
| `logical_date` / `logicalDate` | 論理日 `YYYY-MM-DD` |
| `format_local_hhmm` / `formatLocalHhmm` | ローカル壁時計の `HH:mm`（Mote の転送ラベル用） |
| `format_local_now` / `formatLocalNow` | ローカル壁時計の `YYYY-MM-DD HH:MM:SS`（Folio の `{now}` テンプレート変数用） |
| `millis_until_next_day_boundary` / `millisUntilNextDayBoundary` | 次の `day-start` 境界までの待機ミリ秒（常に正） |

`millis_until_next_day_boundary` は `now` より後の、そのタイムゾーンにおける次の `day-start` の瞬間までのミリ秒を返し、端数は切り上げて最低 1 ミリ秒にする。

- 春の DST 前進で `day-start` が存在しないギャップにある場合、境界はギャップを終える遷移の瞬間（壁時計が `day-start` 以上になった最初の瞬間）とする。
- 秋の DST 後退で `day-start` が重複する場合、両方の出現を候補にし、`now` より後の最も早い出現を返す。
- いずれの場合も待機時間は正の値を返す。

タイムゾーン検証と変換は同梱の IANA TZDB を使う（Rust は `jiff` の `tzdb-bundle-always`、Android は `java.time` の利用可能な Zone ID）。同じ UTC 瞬間と同じ `harmion-settings` 値に対し、Rust と Android は同じ論理日・ローカル時刻・待機時間を返す。

## 5. サーバ経路（`wiki-server`）

- 設定 Content は kind `harmion-settings` だけを持つ。`wiki` kind を付けないため、既存の `list`・購読・リンク索引・transclude・検索には混ざらない。`create_page` / `create_snippet` で `harmion-settings` kind を指定することは拒否する。
- `settings_get` は node 上の全 `harmion-settings` Content を読み、決定論的解決規則で解決した値を `{"settings": {"timezone", "day_start", "daily_template", "new_page_template", "home_sort"}}` で返す。`day_start` は解決済みの `HH:MM` または null。
- `settings_update` は `{"changes": {"harmion.timezone": "Asia/Tokyo", "harmion.day-start": null, ...}}` を受け取る。値が文字列なら設定、null・空文字なら削除。許可するキーはスキーマの5キーだけで、`harmion.timezone` は `validate_timezone`、`harmion.day-start` は `00:00`〜`11:59` の `HH:MM` で検証し、不正値は 400 で拒否する。
- 更新先は候補を `updated_at` 降順・Content ID 昇順に並べた先頭 Content。存在しなければ `kinds = ["harmion-settings"]`・本文空で新規作成する。書き込むのは指定されたキーだけで、ほかの属性・キーは保持する。409 競合時は最新の候補と revision を読み直し、同じ変更キーだけを再適用する（有限回リトライ。尽きた場合は構造化された 409 をそのまま返す）。
- 応答は `{"content": <更新した Content>, "settings": <解決結果>}`。Desktop GUI は `settings_get` / `settings_update` を既存の `WikiSource` 経路で呼び、Android は node を直接購読・更新して同じ `resolveSettings` を使う。
- OAuth の既定 grant は `wiki-server connect` が read `["wiki", "attachment", "harmion-settings"]`、write `["wiki", "snippet", "attachment", "harmion-settings"]` を要求し、Android Folio は read `all`、write `["wiki", "harmion-settings"]` を要求する。Mote（Desktop / Android）は read に `harmion-settings` を追加し、write は従来のまま（設定の書き込み権限を持たない）。

## 6. 実装

- Rust: [crates/settings](../../crates/settings)。定数 `HARMION_SETTINGS_KIND`・`HARMION_TIMEZONE`・`HARMION_DAY_START`・`FOLIO_DAILY_TEMPLATE`・`FOLIO_NEW_PAGE_TEMPLATE`・`FOLIO_HOME_SORT`、`resolve_settings`、`parse_day_start`、`format_day_start`、`validate_timezone`、`resolve_timezone`、`logical_date`、`format_local_hhmm`、`format_local_now`、`millis_until_next_day_boundary`。`harmion-wiki-core`・`mote-core`・`mote-hud` から参照できる。
- Android: [android/sdk](../../android/sdk/src/main/java/org/harmion/sdk/HarmionSettings.kt) の `org.harmion.sdk`。同じ定数・`resolveSettings`・`parseDayStart`・`formatDayStart`・`validateTimezone`・`resolveTimezone`・`logicalDate`・`formatLocalHhmm`・`formatLocalNow`・`millisUntilNextDayBoundary`。`android/folio` と `android/mote` は `:sdk` を共有する。
- Mote（Desktop HUD / Android）: `harmion-settings` を読み、未存在・読み取り権限なし時は端末ローカル TZ と `00:00` にフォールバックする。Wiki 転送日の「今日」「昨日」「日付を選ぶ」の基準日とカレンダー初期日付は `logical_date` / `logicalDate`、転送本文の `HH:mm` ラベルは `format_local_hhmm` / `formatLocalHhmm` を使う。
