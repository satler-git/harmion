# Mote のスヌーズ時刻ピッカー

状態: 記録
対象: Mote Android（[mote](../../apps/mote)）
最終更新: 2026-12-19
正となる実装: [MoteOverlays.kt](../../android/mote/src/main/java/org/harmion/mote/MoteOverlays.kt)

利用者から、Mote Android の時刻ピッカーが使いづらいので、native に寄せるか別の方式にしてほしいという指摘があった。日時指定の時刻選択は `AlertDialog` 内の2つの数値入力欄（`TimeInput`）だけで、Android 標準の時刻ピッカーの操作と違っていた。

## 決定

- 時刻選択は Android 標準と同じ Material 3 の時刻ピッカーダイアログに寄せる。`android.app.TimePickerDialog` はこのアプリのウィンドウテーマ（旧 Material 系）の見た目になり、Mote のダークテーマと揃わないため使わず、Compose Material 3 の `TimePickerDialog` と `TimePicker` を使う。
- 時計文字盤を既定にし、ダイアログ標準の切り替えで文字入力（`TimeInput`）にもできるようにする。
- ダイアログの見出しに選択済みの日付を出し、どの日の時刻を聞いているか分かるようにする。
- 未来でない日時は設定ボタンを無効にし、理由を表示する。日付ピッカーと保存形式は変えない。

## 実装

- [`MoteOverlays.kt`](../../android/mote/src/main/java/org/harmion/mote/MoteOverlays.kt): `SnoozeDateTimeDialog` の時刻選択を `AlertDialog` + `TimeInput` から `TimePickerDialog` + `TimePicker` に変更した。切替ボタンは `TimePickerDialogDefaults.DisplayModeToggle` を使う。見出しは `M月D日の時刻`。

## 確認

- `nix develop .#android --command gradle -p android :mote:testDebugUnitTest :mote:assembleDebug` が成功。
- API 36 のエミュレータで実際の `SnoozeDateTimeDialog` を表示し、日付ピッカーから「次へ」で時刻ダイアログを開いた。時計文字盤、既定値 `04:50`（確認時刻 03:50 の1時間後）、見出し `12月19日の時刻`、`キャンセル`・`設定` を確認した。
- 左下の切替ボタンで文字入力モードに切り替わり、`Hour` / `Minute` の入力欄と、時計へ戻す切替ボタンに変わることを確認した。配色は Mote のダークテーマに従う。
- 確認用の一時画面は削除し、最終差分は `MoteOverlays.kt` と文書のみ。

## 残っていること

- 実機では未確認。エミュレータは既定ロケールが英語のため、切替ボタンの読み上げと `TimeInput` の補助ラベルは英語で出た。端末の言語設定に従う。
