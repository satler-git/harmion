# Harmion Android — リリースと署名

状態: 手順 / 対象: Android アプリ（node・Mote・Folio）の署名リリース
最終更新: 2026-12-19
正となる実装: [android/scripts/release-app.sh](../../android/scripts/release-app.sh)、[android/release-apps.toml](../../android/release-apps.toml)、[.github/workflows/release-android.yml](../../.github/workflows/release-android.yml)

## 1. 識別子
- applicationId: `dev.satler.harmion`
- code namespace: `org.harmion.android`（サービス/AIDL/Activityのクラス名はこのまま。
  SDKは `dev.satler.harmion/org.harmion.android.service.HarmionNodeService` を bind する）
- 署名を変えると同一applicationIdの更新としてインストールできない。release鍵は
  **アプリの寿命と同じ**期間保持する。
- `versionName` はGitHub Actionsのrelease workflowだけが `HARMION_OFFICIAL_RELEASE=true`
  で `version.properties` の値にする。debugとローカルの `release-app.sh` は
  `<versionName>-dev`。

## 2. 鍵の保管（1Password）
1Passwordの **1つのDocumentアイテム** にkeystoreとメタデータをまとめる。

| 項目 | 値 |
|---|---|
| Vault | `harmion`（`OP_VAULT`で変更可） |
| アイテム | `Harmion release keystore`（Document） |
| ファイル | `harmion-release.jks` |
| フィールド `pass` | keystoreパスワード（concealed） |
| フィールド `key psas` | 鍵パスワード（concealed、通常は`pass`と同じ） |
| フィールド `alias` | 鍵エイリアス（`harmion`） |
| フィールド `cert_sha256` | 署名証明書のSHA-256 |

アプリごとに別のDocumentアイテムを持つ。現在は vault `harmion` に次の3つがある。

- `Harmion release keystore` — node app (`android/app`)
- `Mote release keystore` — Mote (`android/mote`)
- `Folio release keystore` — Folio (`android/folio`)

新しいリリースは `android/release-apps.toml` と `android/scripts/release-app.sh` を使う。
新しいリリースは `android/scripts/release-app.sh` が manifest と 1Password から署名資材を読み出す。`release-1password.sh` は node app 用の旧スクリプトとして残している。読み出しは次の順:
1. `op document get "Harmion release keystore" --vault harmion --out-file ...`
2. `op item get ... --format=json` からラベルで `pass` / `key psas` / `alias` / `cert_sha256` を取得
3. keystoreから証明書SHA-256を再計算し、`cert_sha256` と不一致ならビルドを中止

フィールド名を変えた場合は `OP_PASSWORD_LABEL` / `OP_KEY_PASSWORD_LABEL` / `OP_ALIAS_LABEL` /
`OP_CERT_LABEL` で上書きできる。`key psas` が空の場合は `key_password` なども自動で試す。

## 3. 初回の鍵作成
```bash
nix develop .#android
./android/scripts/new-release-keystore.sh --app folio --register
```
- `--app <module>` は `android/release-apps.toml` の `op_item` からアイテム名とファイル名を決める（既定は `app`）。
- RSA 4096 / PKCS12 / 有効期限10000日 / alias `harmion`
- `--register` は1PasswordのDocumentアイテムを作成し、keystore・`pass`・`key psas`・`alias`・`cert_sha256` を読み戻して照合する。
- 既存ファイルと既存アイテムは上書きしない。鍵を作り直すと同一applicationIdの更新ができなくなるので、失う前にオフラインバックアップを取る。

`--register` を付けない場合は、スクリプトが表示するコマンドで保存する:
```bash
op document create target/release-keystore/folio-release.jks \
  --title "Folio release keystore" --vault "harmion"
op item edit "Folio release keystore" --vault "harmion" \
  "pass=..." "key psas=..." "alias=harmion" "cert_sha256=..."
```
保存後、作業ディレクトリのkeystoreは削除してよい（1Passwordが正）。

## 4. リリースビルド
1Password CLIのデスクトップアプリ連携を有効にした状態で:
```bash
nix develop .#android
./android/scripts/release-app.sh node-v0.2.2
```
- 第1引数は `android/release-apps.toml` の `tag_prefix` に一致するタグ（例: `node-v0.2.2` / `mote-v0.2.2` / `folio-v0.1.0`）。
- `version.properties` とタグの `versionName` を照合し、前回タグより `versionCode` が大きいことを確認する。実際の `versionCode` は基準値にコミット数から決まる値を足して渡す。
- 1Passwordからkeystoreを一時ディレクトリへ取得（0600、終了時に削除）
- `cert_sha256` とkeystoreの証明書を照合
- 証明書SHA-256を `-PharmionNodeCertSha256=<sha>` としてSDKのピンに注入
- 対象モジュールの `:assembleRelease` を実行し、`apksigner verify --print-certs` で照合
- 成果物: `target/release/<artifact>-v<version>.apk`、mapping、`-cert-sha256.txt`、`-SHA256SUMS`

バージョンは `android/<app>/version.properties` が正。タグ付け時は workflow が `HARMION_OFFICIAL_RELEASE=true` で版名を固定し、ローカルの `release-app.sh` は開発版としてビルドする。

ローカル鍵でのテスト（実鍵をコミットしない）:
```bash
HARMION_KEYSTORE=/path/to/test.jks \
HARMION_KEYSTORE_PASSWORD=... HARMION_KEY_ALIAS=harmion HARMION_KEY_PASSWORD=... \
./android/scripts/release-app.sh node-v0.2.2
```
`HARMION_KEYSTORE` が設定されていれば1Passwordは参照しない。

## 5. 証明書ピン（重要）
- SDKはノードアプリの署名証明書SHA-256を `BuildConfig.NODE_CERT_SHA256` で照合する。
- `release-app.sh` は `release-apps.toml` の `[node].op_item` から `cert_sha256` を読み、SDKのピンに使う。
  Mote自身の署名証明書とは別物。ローカル鍵で試すときは `HARMION_NODE_CERT_SHA256` で上書きできる。
- debugの既定値は開発用debug証明書。**release APKを配布する場合、クライアントアプリが使う
  SDKも同じrelease証明書のSHA-256でビルドする必要がある**:
  ```bash
  gradle :sdk:... -PharmionNodeCertSha256=<release sha>
  ```
- Play App Signingを使う場合、端末にインストールされる証明書はGoogleの**app signing
  certificate**であり、upload keyではない。ピンにはPlay Consoleの
  「アプリ署名証明書」のSHA-256を使う。upload keyは1Passwordで保管する。

## 6. インストールと更新

### 6.1 production署名のdebug build（データを消さずに実機確認）
既存のproduction署名アプリを更新してUIを確認するときは、debugビルドを
production keystoreで署名する。署名が一致するため `adb install -r` でデータを
保持したまま更新できる。

```bash
nix develop .#android
./android/scripts/install-dev-app.sh --app app --skip-rust --device 192.168.0.8:40345
```

- `--app app,mote` / `--all` で対象を選択（既定は `app` のみ）。
- `--no-install` は署名APKの生成だけ、`--no-build` は既存debug APKの署名だけ、
  `--skip-rust` は既存の `jniLibs` を再利用する。
- `--no-launch` はインストール後にアプリを起動しない。
- 出力は既定で `target/prod-signing/<artifact>-debug-prod.apk`。
- keystoreは `0700` の一時ディレクトリに取得し、終了時に削除する。パスワードや
  keystoreはログに出力しない。1Passwordのdesktop app連携が必要。
- NixOSではsystemの `/run/wrappers/bin/op` を優先する。別のCLIを使う場合は
  `OP_BIN` で明示する。

```bash
adb install -r target/release/harmion-release.apk
```
- debug APKとrelease APKは同じ `dev.satler.harmion`。通常のdebug署名は
  productionと異なるため共存できず、`INSTALL_FAILED_UPDATE_INCOMPATIBLE` になる。
  6.1のproduction署名debug buildだけはproductionと同じ署名なので更新できる。
  `release`を試す前に通常のdebugをアンインストールする場合はアプリデータも消える。
  ノードを保持したい場合は6.1を使うか、別端末/ユーザーで試す。
- 更新は同じapplicationId・同じ署名鍵・より大きい `versionCode` が必須。
- 署名鍵を失うと更新不可。1PasswordのDocumentとオフラインバックアップを維持する。

## 7. リリース前チェックリスト
- [ ] `cargo test`（node / android / sdk-native / net-native / store-sqlite / runtime）
- [ ] `gradle :app:assembleDebug :testclient:assembleDebug`
- [ ] `./android/scripts/owner-smoke.sh`
- [ ] エミュレータで承認E2E（要求→差分/期限→指紋→接続完了→要求元アプリへ戻る）
- [ ] F-04: 未承認status拒否／HOME後のidle stop／次操作でのオンデマンド起動
- [ ] `versionCode` を更新
- [ ] `./android/scripts/release-app.sh <app>-v<version>` で署名・証明書照合（`release-1password.sh` は node app 用の旧経路）
- [ ] APKを実機へインストールし、初期化・所有者登録・更新を確認
- [ ] タグ/CHANGELOG（任意）

## 8. CIでの利用
- `OP_SERVICE_ACCOUNT_TOKEN` を使う場合は、対象Vaultへのread-only権限を付与する。
- keystore Documentと署名アイテムを読めるサービスアカウントを作り、CIのsecretに保存する。
- 署名済みAPKと証明書SHA-256をアーティファクトに残す。パスワードやkeystoreはログに出さない。

## Nightly（Android 3アプリ）

毎日 04:23 JST（19:23 UTC）のスケジュール実行（`nightly-android`）で、その時点の `main` の先頭コミットを対象にする。`main` の push ごとにはビルドしない。GitHub のスケジュール実行は数分から十数時間遅れることがあり、負荷が高いとその回が実行されないこともある。開始時刻は保証されない。先頭コミットに `ci` の成功実行が無い（失敗・実行中・未実行）日は何も公開しない。手動で流す場合は Actions から `nightly-android` を実行する。失敗したアプリだけを公開し直す場合は、実行画面の Re-run failed jobs を使う。

前回そのアプリで公開した nightly からの差分を調べる。初回は3アプリが対象。アプリ固有の Android ディレクトリだけの変更はそのアプリ、SDK・Rust クレート・ロックファイル・署名ビルド設定などの共通入力の変更は3アプリをビルドする。文書だけの変更はスキップする。1日分の変更はまとめて1回ビルドされる。

タグと Release 名は例として `folio-v0.0.1-nightly.284`。末尾は完全な Git 履歴のコミット数。ビルドごとに固有のタグを使い、同一 applicationId・同一 release 鍵で署名した APK を GitHub Pre-release として配布する。Obtainium のアプリ別設定リンクは [README](../../README.md#androidobtainium) にある。

APK の versionCode は各アプリの version.properties の基準値にコミット数の2倍を足し、正式版・RC・開発版ではさらに1を足す。同じコミットの nightly から正式版へ、また次の main の nightly へ更新できる。過去の正式版へ戻る場合は、その APK の versionCode が低いため上書きできない。正式版のタグ付け時は従来どおり基準値を増やす。
