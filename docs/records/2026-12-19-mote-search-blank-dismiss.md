# Mote の空の検索欄からフォーカスを外したときの復帰

状態: 記録
対象: Mote Android（[mote](../../apps/mote)）
最終更新: 2026-12-19
正となる実装: [MoteScreen.kt](../../android/mote/src/main/java/org/harmion/mote/MoteScreen.kt)・[MoteHomeHeader.kt](../../android/mote/src/main/java/org/harmion/mote/MoteHomeHeader.kt)・[MoteSearchUi.kt](../../android/mote/src/main/java/org/harmion/mote/MoteSearchUi.kt)

利用者から、Mote Android で検索を開き、何も入力せずに検索欄の外をタップして IME を閉じると、空の検索画面のまま残るという指摘があった。元の画面に戻るには検索画面をもう一度閉じる必要があり、余分な操作になっていた。

## 決定

- 検索語が空の間に検索欄からフォーカスが外れたら、検索を閉じて検索開始前の一覧とフィルターへ戻す。
- 検索語が入力されている場合は、フォーカスを外して IME を閉じても検索と結果を保持する。
- 検索欄の外をタップしたときと、IME を閉じたときのどちらも同じ扱いにする。

## 実装

- [`MoteSearchUi.kt`](../../android/mote/src/main/java/org/harmion/mote/MoteSearchUi.kt): `SearchField` がフォーカス状態の変化を `onFocusChanged` で通知するようにした。
- [`MoteHomeHeader.kt`](../../android/mote/src/main/java/org/harmion/mote/MoteHomeHeader.kt): 検索欄のフォーカス通知を画面へ渡す。
- [`MoteScreen.kt`](../../android/mote/src/main/java/org/harmion/mote/MoteScreen.kt): 検索欄のフォーカスが外れたとき、検索中かつ検索語が空なら `closeSearch()` を呼ぶ。外をタップしたときの `dismissInput()` も同じ条件で検索を閉じる。

## 確認

- `nix develop .#android --command gradle -p android :mote:testDebugUnitTest :mote:assembleDebug` が成功。
