# Android ノードの健全性・自動復旧と CI テスト範囲

状態: 記録
対象: Android ノードの起動・状態監視・バックグラウンド同期の復旧、CI のテスト範囲
最終更新: 2026-12-01
正となる実装: `android/app/src/main/java/org/harmion/android/core/NodeHealth.kt`、`SyncReport.kt`、`NodeRuntimeController.kt`、`SyncScheduler.kt`、`.github/workflows/ci.yml`

## 1. 背景

Android ノードはプロセスの予告終了、ネットワーク切り替え、ネイティブハンドルの消失を
前提にしているが、復旧は「次に `ensureStarted()` が呼ばれたら起動する」だけだった。
起動に失敗しても理由はどこにも残らず、状態取得が失敗しても古いスナップショットを
返し続け、バックグラウンド同期の失敗は `runCatching` で握りつぶして
`Result.success()` にしていた。UI にも再起動の入口がなかった。

CI は Rust 全体と Android の `:sdk` / `:folio` だけをテストしており、ノードアプリ
（`:app`）と Mote（`:mote`）の unit test は実行していなかった。`:app` の lint は
既存のエラーで落ちる状態だった。

## 2. 変更

### 2.1 健全性モデル

`NodeHealth` と `NodePhase`（`STOPPED` / `STARTING` / `RUNNING` / `DEGRADED` / `FAILED`）
を追加した。ネイティブの status は同期進捗とピア数の正本のままにし、起動・状態監視の
成否はホスト側の `StateFlow` として独立に持つ。`RecoveryPolicy` に再試行回数・
バックオフ・状態監視の閾値を集約し、Android や JNI なしで単体テストできるようにした。

### 2.2 起動失敗の再試行

`NodeRuntimeController.startLocked()` は iroh → HTTPS フォールバックの両方が失敗したら、
最後のエラーコードとメッセージを `NodeHealth` に記録する。1秒・5秒・15秒・60秒の
指数バックオフで最大4回まで自動再試行し、上限に達したら `FAILED` にして自動再試行を
止める。`acquire()` で参照が0から1になったときは再試行予算を戻すので、次に UI や
Worker がノードを使うときは再挑戦する。データは削除しない。

### 2.3 状態監視による再起動

状態取得が3回連続で失敗したら、`startMutex` の下でランタイムを停止・再起動する。
`unknown_handle` は閾値を待たずに即座に再起動する。再起動は `recoveryJob` で
1本に畳み、停止・再起動中に届いた古い status 応答は `handle` の一致で捨てる。
状態監視の再起動は最大3回までで、3回連続の status 成功で予算を戻す。上限に達したら
`FAILED` にして自動再起動を止め、UI の再試行に委ねる。停止は `NonCancellable` で実行し、
呼び出し元のキャンセルでネイティブ停止が抜けないようにする。

### 2.4 同期呼び出しの復旧

手動同期とバックグラウンド同期が `unknown_handle` / `not_running` を返した場合は、
ハンドルを捨てて一度だけ起動し直し、同じ呼び出しを再試行する。手動同期の
`force` は再起動後にもう一度ポリシーゲートを開いてから呼ぶ。

### 2.5 WorkManager

`SyncWorker` は次のように結果を分ける。

- 未初期化・同期ポリシーによる停止: `Result.success()`（再試行しても変わらない）
- 起動失敗・一時的なネイティブエラー（`io` / `start_failed` / `unknown_handle` /
  `transport` / `bridge` など）: 指数バックオフで最大4回 `Result.retry()`
- 恒久的なエラー、または再試行上限: `Result.success()`（periodic work の `failure` は
  再投入されないため、次の周期で再挑戦する）

`SyncScheduler` の定期・即時 WorkRequest に 30 秒の指数バックオフを設定した。
`IssueCheckWorker` も起動失敗を3回まで再試行する。`CancellationException` は
握りつぶさず再送出する。

### 2.6 UI

ホーム画面の状態カードは `FAILED` のときだけ「起動できません」と「再試行」を出す。
理由の詳細は出さない（利用者の行動が変わらないため）。設定に再起動ボタンは置かず、
ウィジェットも「停止中」のままにする。同期レポートの集計は `Home.kt` から
`core/SyncReport.kt` へ移し、テスト可能にした。

### 2.7 承認画面の API レベル

`ApprovalActivity` は `getLaunchedFromPackage()` を無条件に呼んでいた。この API は
API 34 以降なので、minSdk 29 の端末では承認画面の起動時にクラッシュし得た。
API 34+ では従来どおり `getLaunchedFromPackage()`、API 29–33 では
`referrer` の `android-app://` host を使うようにした。起動元パッケージの照合は
どちらでも行う。

スキャナの layout にあった `android:tint` は AppCompat の lint エラーで、アイコンは
もともと白だったため削除した。

## 3. テスト

追加した `:app` の unit test（5クラス・23件。既存2クラス・7件と合わせて7クラス・30件）:

- `NodeHealthTest`: 既定値、バックオフの値と上限、自動再試行の上限、状態監視の閾値
- `RuntimeSnapshotTest`: 完全な status、欠損セクション、null/空文字の扱い
- `NativeReplyTest`: 成功応答、エラー応答、`require()` の例外、不正 JSON の `bridge`
- `SyncReportTest`: ピアごとの成功・失敗、`membership` の読み飛ばし、レポート欠損
- `SyncWorkerPolicyTest`: 未初期化・ポリシー停止・起動失敗・一時エラー・恒久エラー

Rust 側は `crates/android/src/api.rs` に「2つ目の start が失敗しても、最初の
ランタイムを止めた後に再度 start できる」テストを追加した。

検証（2026-12-01）:

```sh
nix develop .#android --command bash -lc \
  'cd android && gradle --no-daemon -PharmionRustAbis=arm64-v8a \
     :app:testDebugUnitTest :sdk:testDebugUnitTest \
     :mote:testDebugUnitTest :folio:testDebugUnitTest \
     :app:lintDebug :sdk:lintDebug :mote:lintDebug :folio:lintDebug'
```

- `:app` 30件、`:sdk` 12件、`:mote` 53件、`:folio` 185件。失敗0。
  同日に並行して進んだ Folio/SDK の変更で `:sdk` のテスト構成は変わっており、
  変更後の `:sdk` は7件で成功した。`:app` は変更後も30件で成功している。
- 4アプリの `lintDebug` が成功（`:app` の既存3エラーを解消）。
- `cargo test -p harmion-android --locked` が5件成功。
- `cargo test --workspace --locked` が成功。

## 4. CI

`.github/workflows/ci.yml` の `android` job を次のように広げた。

- ビルド: `:app` / `:sdk` / `:mote` / `:folio`
- unit test: `:app` / `:sdk` / `:mote` / `:folio`
- lint: `:app` / `:sdk` / `:mote` / `:folio`

`worker` job に `node --check deploy/cloudflare/src/worker.js` と
`host-api.js` の構文検査を追加した。Rust の `cargo test --workspace` は従来どおり
native・Android JNI・Worker の Rust 側を含む。

## 5. 残り

- 実機でプロセス kill、機内モード、ネイティブハンドル消失を再現した復旧試験は未実施。
- 状態取得のタイムアウトは未実装。JNI 呼び出しがブロックすると poll は待ち続ける。
- ノードディレクトリが `node.json` なしで部分的に残った場合、`ProtectedDir::create` が
  EEXIST で失敗するため Onboarding の再試行では復旧できない（ネイティブの修復が必要）。
  `admin.secret` の不整合、スキーマ非対応、listener 死亡が status に出ない問題も未修復。
- `:app` の instrumented test（`androidTest`）はまだ無い。承認画面と
  `HarmionNodeService` の Binder 境界は実機・エミュレータで確認する必要がある。
