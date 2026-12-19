# Mote Android版のライブ検索（初期要件）

状態: 実装済み / 対象: Mote Android / 最終更新: 2026-12-19
正となる実装: [`MoteScreen.kt`](../../../android/mote/src/main/java/org/harmion/mote/MoteScreen.kt)・[`MoteViewModel.kt`](../../../android/mote/src/main/java/org/harmion/mote/MoteViewModel.kt)・[`MoteSearch.kt`](../../../android/mote/src/main/java/org/harmion/mote/MoteSearch.kt)・[`CaptureRepository.kt`](../../../android/mote/src/main/java/org/harmion/mote/CaptureRepository.kt)。検索は[標準検索](../../core/search.md) の v1 を使う（C-10）。

## 目的

Captureが一時的に増えたときや、過去のCaptureを見返したいときに、覚えている語句から目的のCaptureをすぐに見つけられるようにする。

## 検索操作

- ホーム画面から検索欄を開ける。
- 検索欄への入力に合わせて、その場で結果を更新する。検索の確定操作は不要とする。
- ヘッダーの検索欄をタップすると検索を開く。通常時はヘッダーの左に検索欄、右に同期と設定を置く。
- 検索開始時は、現在表示しているSnoozed／Inbox／ArchivedとPinnedの状態を引き継ぐ。
- 検索中もSnoozed／Inbox／ArchivedとPinnedを切り替えられる。切り替えても検索語は保持する。アーカイブ済みのCaptureはArchivedで検索できる。
- 検索語を消すと、現在のフィルターに対応する通常の一覧に戻る。検索を閉じると、検索開始前の一覧に戻る。
- 検索語が空のまま検索欄からフォーカスを外すと、検索を閉じて検索開始前の一覧に戻る。

## 一致判定と結果表示

- 検索語は接続先ノードの `search` に渡し、`fields` は本文だけを指定する。複数語は空白区切りの AND、部分一致、文字レベルの typo 許容、正規化は[標準検索の契約](../../core/search.md#3-一致と順位)に従う。読み替えは行わない。
- 結果は標準検索の順位（一致した欄・完全一致/typo の語数、全欄の一致回数、最終編集時刻、Content ID）に従って表示する。
- 検索結果の抜粋は標準検索が返す一致箇所の周辺を使う。
- 結果からCaptureの詳細を開ける。詳細から戻ったときは、検索語とフィルターを保持する。
- 一致するCaptureがない場合は、その旨を表示する。読み込み中や再接続中、ノードが応答できない場合は、その状態を表示する。

## データと更新

- アプリと端末内に検索索引を持たない。入力ごとに接続先ノード（同じ端末内で動くローカルノード）の Search API へ問い合わせる（D-25）。
- 入力ごとの問い合わせは外部ネットワークへの送信ではない。古い検索語の応答が後から届いても、現在の検索語の結果を上書きしない。
- 検索中に購読から追加・更新・削除が届いた場合は、同じ検索語とフィルターで Search API へ問い合わせ直して結果を更新する。
- ノードが停止している間は検索できない。購読キャッシュから端末内の代替検索をしない（D-25）。
- `filter` には Snoozed／Inbox／Archived・Pinned・アーカイブの状態を Query 条件として渡す。

## 利用後に見直す点

- Inbox内で特定のCaptureを探す場面と、Allに広げてアーカイブ済みのCaptureを探す場面が、それぞれどの程度あるか。
- Captureが増えたときも、入力に対して結果がすぐに更新されるか。
- 複数語検索と typo 許容が実際のCapture検索で役立つか。
