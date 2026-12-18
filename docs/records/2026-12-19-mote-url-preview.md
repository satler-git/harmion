# Mote の URL プレビュー

状態: 記録
対象: Mote Android とデスクトップ HUD（[mote](../../apps/mote)、[mote-hud](../../apps/mote-hud)）
最終更新: 2026-12-19
正となる実装: [LinkPreview.kt](../../android/mote/src/main/java/org/harmion/mote/LinkPreview.kt)、[MoteLinks.kt](../../android/mote/src/main/java/org/harmion/mote/MoteLinks.kt)、[link_preview.rs](../../apps/mote-hud/src/link_preview.rs)

利用者から、Mote Android と HUD の本文に URL プレビューカードを出したいという要望があった。取得はノードではなくクライアントが行い、保存は端末ローカルのキャッシュに留める。OGP はタイトル・説明・画像まで取得する。取得できない場合も本文中の URL はアクセント色・下線でタップ可能にする、という条件で実装した。

## 決定

- ノードは本文の URL を解釈しない。クライアントがリンク先へ直接 HTTPS で取得する。
- プレビューは本文中で最初に現れる URL の1件だけ。2つ目以降は下線とタップだけ。本文に URL を含む Capture が対象で、検索結果の抜粋はリンク表示だけ。
- OGP のタイトル・説明・画像を取得する。Twitter Card、`<title>`、`meta name="description"` にフォールバックする。
- 取得結果は端末ローカルのキャッシュにだけ置き、Content 属性や本文には書かず、同期もしない。
- 取得失敗・タイムアウト時はカードを出さず、テキストのリンク表示だけにする。
- 取得は HTTPS のみ（平文 HTTP と HTTP の画像は取得しない）。本文の HTTP URL もリンクとしては表示する。

## 実装

### Mote Android

- [`LinkPreview.kt`](../../android/mote/src/main/java/org/harmion/mote/LinkPreview.kt): URL 検出（文末の句読点と対応の取れない閉じ括弧を除く）、OGP 解析、文字コード判定、HTTPS 取得、ローカルキャッシュ。
- キャッシュは `cacheDir/mote-link-previews/<URL の SHA-256>.json` と `.img`。有効期間7日、最大128件。接続5秒・読み取り6秒、HTML 512 KiB、画像4 MiB、同時取得4件。
- [`MoteLinks.kt`](../../android/mote/src/main/java/org/harmion/mote/MoteLinks.kt): `LinkifiedText` が `LinkAnnotation.Url` で全 URL をアクセント色＋下線・タップ可能にし、`LinkPreviewCard` がカードを描く。
- 一覧（短文・長文）、詳細、長文画面、共有画面に適用した。一覧は画像56dp・タイトル1行・説明1行、詳細は画像180dpの下にタイトル・説明・ホスト。共有画面はプレビュー取得まで従来の見出しをリンク表示にし、取得後は編集ボタン付きのカードにする。
- 取得は ViewModel の `LinkPreviews` が行い、画面は `LaunchedEffect` で最初の URL を要求する。

### Mote HUD

- [`link_preview.rs`](../../apps/mote-hud/src/link_preview.rs): URL 検出、OGP 解析、`reqwest`（blocking、rustls + ring）による HTTPS 取得、キャッシュ、`rich_text` のリンクスパン、カード描画。
- キャッシュは `$XDG_STATE_HOME/mote/link-previews/`（`MOTE_STATE_DIR` を尊重）の `<SHA-256>.json` と `.img`。0600、有効期間7日、接続4秒・全体8秒、HTML 512 KiB、画像4 MiB、同時取得8件。
- 一覧の行高はプレビューがある行だけ 52px + 上余白6px を足す。詳細は画像180pxのカード。URL クリックは `xdg-open`（失敗時は `gio open`）。カードやリンクのクリックは行の選択・詳細を開かない。
- `--snapshot` のフィクスチャに URL を含む行とプレビューを1件追加し、リンク表示とカードを確認できるようにした。

## 確認

- Android: `nix develop .#android --command gradle -p android :mote:testDebugUnitTest` が通過（URL 検出・句読点除外・Unicode 空白・OGP 解析・文字コード・ホスト抽出・長文スライスの URL 分割のテスト13件を追加）。`:mote:assembleDebug` も通過。
- HUD: `cargo test -p mote-hud` が 46 件通過、`cargo clippy -p mote-hud --all-targets -- -D warnings` が警告なし。
- HUD の `--snapshot` を描画し、本文中の2つの URL が両方ともアクセント色＋下線になり、最初の URL の下だけにカードが出ることを確認した。画像付きのカードも `img` の描画を確認した。
- 一時テストで `https://example.com/` を実際に取得し、`<title>` のフォールバックが取れることを確認した（テストは残していない）。
- 監査で、Android の Unicode 空白境界・meta 属性内の `>`・失敗時の画像フォールバック・リダイレクトの HTTPS 強制・キャッシュ破損対策・長文スライスの URL 分断を修正した。HUD の HTTPS 強制・詳細カードの再描画・括弧付き URL・エンティティの一括デコード・空メタデータのフォールバック・画像検証・BOM/文字コード・取得スレッドのパニック時処理・キャッシュの一時ファイル衝突を修正した。

## 残っていること

- Mote Android はエミュレータのシステムイメージが開発シェルに入っておらず、実画面での確認をしていない。APK のビルドと単体テストまで。
- HUD は `--snapshot` での確認までで、niri 上の実画面では未確認。
