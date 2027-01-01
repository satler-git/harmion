# ドキュメント

最終更新: 2026-12-31

ここが唯一の索引。`docs/README.md` に無い文書は存在しない扱いにする。ルートの [README.md](../README.md) は入口だけを持つ。

## 読み方

- 各文書の先頭に `状態` / `対象` / `最終更新` / `正となる実装` を置く。まず `状態` を見る。
- `状態` は **要件 / 設計 / 実装済み / 手順 / 計画 / 記録** の6語だけを使う。
- 作業の番号は [roadmap.md](roadmap.md) の ID（`D-` 決定、`S-` スパイク、`W-`/`M-`/`L-`/`C-`/`A-`/`P-`/`T-` 作業）で参照する。
- **`Phase` という語は使わない。** 旧文書の Phase 番号は互いに衝突しており、どれを指すか一意でない。

## 計画

| 文書 | 内容 | 状態 |
|---|---|---|
| [roadmap.md](roadmap.md) | 決定・作業項目・ゲート（作業 ID の正本） | 計画 |

## core — 基盤

| 文書 | 内容 | 状態 |
|---|---|---|
| [requirements.md](core/requirements.md) | 仕様と設計方針（正本） | 要件 |
| [settings.md](core/settings.md) | `harmion-settings` のスキーマ・決定論的解決規則・タイムゾーンと論理日計算 | 設計 |
| [architecture.md](core/architecture.md) | パッケージ構成と責務 | 設計 |
| [domain.md](core/domain.md) | 内部表現・同期・競合の初期設計 | 設計 |
| [app-api.md](core/app-api.md) | 取得・編集・購読・OAuth・同期フロンティアの契約 | 実装済み |
| [frontier-api.md](core/frontier-api.md) | 同期フロンティアの取得と待機の契約 | 実装済み |
| [membership.md](core/membership.md) | 参加・退役の設計判断 | 実装済み |
| [owner-auth.md](core/owner-auth.md) | 所有者認証と R2 承認 | 実装済み（SSH assertion。パスキー以降は設計） |
| [node-management.md](core/node-management.md) | ノード管理の再設計（管理プレーン・UDS/SSH・TUI・アプリ認可） | 実装済み |
| [owner-auth-memo.md](core/owner-auth-memo.md) | 所有者鍵・OS 鍵保管の旧メモ（未採用） | 記録 |
| [interpreter-memo.md](core/interpreter-memo.md) | Interpreter v1 時点の現状と仕様改善の検討材料（現行契約は v2） | 記録 |
| [search.md](core/search.md) | 標準検索の要件 | 要件 |
| [cloudflare.md](core/cloudflare.md) | 中継（Workers/DO）の設計と現状 | 設計（実装・デプロイ済み） |
| [attachments.md](core/attachments.md) | 添付（バイナリ）の要件 | 要件 |
| [offline-cache.md](core/offline-cache.md) | SDK の購読キャッシュ・未送信操作・復旧の要件案 | 要件 |

## contracts — API 契約（正本）

| 文書 | 内容 | 状態 |
|---|---|---|
| [app-save-v1.md](../contracts/app-save-v1.md) | App の保存要求・再送・ローカル状態 v1 | 実装済み |
| [export-v1.md](../contracts/export-v1.md) | 所有者向け Export v1 の形式 | 実装済み |
| [https-peer-v2-draft.md](../contracts/https-peer-v2-draft.md) | 署名 HTTPS Peer v2 の設計と wire 契約 | 設計（実装・デプロイ済み） |
| [interpreter-v1.md](../contracts/interpreter-v1.md) | Interpreter v1 契約の履歴 | 記録（v2 へ置換済み） |
| [interpreter-v2.md](../contracts/interpreter-v2.md) | Interpreter v2 の登録・発見・呼び出し・Provider 接続・認可 | 実装済み |
| [membership-v1.md](../contracts/membership-v1.md) | 参加・退役証明 v1 | 実装済み |
| [peer-v1.md](../contracts/peer-v1.md) | Peer HTTPS v1 と iroh のメッセージ契約 | 実装済み |
| [record-v1.md](../contracts/record-v1.md) | 更新レコード v1 の保存・Peer 中継形式 | 実装済み |

## apps — 利用アプリ

| 文書 | 内容 | 状態 |
|---|---|---|
| [node/requirements.md](apps/node/requirements.md) | Android ノードの要件と実装指針 | 要件 |
| [node/design.md](apps/node/design.md) | Android ノードの設計と実装状態 | 実装済み |
| [mote/requirements.md](apps/mote/requirements.md) | Mote の要件 v0.2 | 要件 |
| [mote/design.md](apps/mote/design.md) | Mote の設計と起動手順 | 実装済み |
| [mote/voice.md](apps/mote/voice.md) | 音声入力の検証（モデル比較・録音） | 記録（保留。D-1・D-2） |
| [mote/recovery.md](apps/mote/recovery.md) | 失敗時の振る舞い | 設計（テキスト部分は実装済み） |
| [mote/cli.md](apps/mote/cli.md) | Mote CLI | 実装済み（V1） |
| [mote/search.md](apps/mote/search.md) | Android のライブ検索 | 実装済み |
| [mote/hud.md](apps/mote/hud.md) | デスクトップ HUD の設計と実装 | 実装済み |
| [mote/hud-install.md](apps/mote/hud-install.md) | HUD の導入 | 手順 |
| [folio/requirements.md](apps/folio/requirements.md) | Folio の要件（v1 草案） | 要件 |
| [folio/design.md](apps/folio/design.md) | Desktop の作り直しの設計（骨格・体験・視覚言語） | 設計 |
| [folio/composition.md](apps/folio/composition.md) | 参照表示と合成編集の現状整理 | 記録 |
| [folio/daily-note.md](apps/folio/daily-note.md) | デイリーノートの要件 | 要件 |
| [folio/android-design.md](apps/folio/android-design.md) | Folio Android の画面設計 | 設計 |
| [folio/android-navigation-and-editor.md](apps/folio/android-navigation-and-editor.md) | Folio Android のタブ・下部操作・検索・本文表示の実装要件と受け入れ条件 | 設計 |
| [関連ページのモック](assets/source/folio-related-pages.html) | 本文との境界と2段階のリンク経路を確認する HTML | 検討用 |
| [folio/status.md](apps/folio/status.md) | Folio の実装状況（唯一の実装状況） | 実装済み |
| [folio/text-buffer.md](apps/folio/text-buffer.md) | Desktop の本文バッファとビューの分離・同期・ライフサイクル | 設計 |
| [folio/core-boundary.md](apps/folio/core-boundary.md) | 文書セマンティクスを core と Kotlin のどちらに置くか | 設計 |
| [mcp/design.md](apps/mcp/design.md) | Harmion MCP サーバーの設計（権限境界・トランスポート・ツール契約・カタログ同期） | 実装済み |

Ledger は [roadmap.md](roadmap.md) の `L-` 項目として未着手。文書は実装開始時に作る。

## ops — 手順と出荷

| 文書 | 内容 | 状態 |
|---|---|---|
| [shipping.md](ops/shipping.md) | 出荷（CI/CD・署名・secret）の設計 | 設計（実装済み） |
| [admin.md](ops/admin.md) | harmion-admin の再設計 | 歴史的記録（管理 Web は廃止し CLI/TUI に置換） |
| [admin-worker.md](ops/admin-worker.md) | Worker 管理 API の情報設計 | 歴史的記録（Worker管理APIは維持、同梱Web UIは廃止） |
| [ui-copy.md](ops/ui-copy.md) | UI コピーの監査と方針 | 記録（P0 実装済み） |
| [linux-service.md](ops/linux-service.md) | Linux user service と日常運用 | 手順 |
| [native-quickstart.md](ops/native-quickstart.md) | native 複数ノード同期 | 手順 |
| [android-release.md](ops/android-release.md) | Android のリリースと署名 | 手順 |
| [android-emulator.md](ops/android-emulator.md) | エミュレータでの検証 | 手順 |
| [licenses.md](ops/licenses.md) | サードパーティライセンス表記 | 手順 |

## records — 記録（追記のみ）

| 文書 | 内容 |
|---|---|
| [2026-12-30-harmion-mcp-server.md](records/2026-12-30-harmion-mcp-server.md) | Harmion MCP サーバー（A-3）Step 1〜2b の実装と実ノード E2E（2026-12-30） |
| [2026-12-30-wiki-links-provider.md](records/2026-12-30-wiki-links-provider.md) | built-in Provider `wiki/links` と Folio の汎用引数パーサ（W-13）（2026-12-30） |
| [2026-12-30-interpreter-v2-and-audit-hardening.md](records/2026-12-30-interpreter-v2-and-audit-hardening.md) | Interpreter v2 完了と敵対的監査修正（2026-12-30） |
| [2026-12-29-folio-core-drift-audit.md](records/2026-12-29-folio-core-drift-audit.md) | Folio 文書セマンティクスの core 境界ドリフト棚卸し（2026-12-29） |
| [2026-12-27-crate2nix-packages.md](records/2026-12-27-crate2nix-packages.md) | native package を crate2nix に移行（2026-12-27） |
| [2026-12-27-crane-package-sources.md](records/2026-12-27-crane-package-sources.md) | native package の crane 化とパッケージ単位のソース絞り込み（2026-12-27） |
| [2026-12-27-wiki-connect-approval-ux.md](records/2026-12-27-wiki-connect-approval-ux.md) | Wiki 接続の取り下げと TUI 承認の Provider 置き換え（2026-12-27） |
| [2026-12-27-wiki-provider-token-refresh.md](records/2026-12-27-wiki-provider-token-refresh.md) | Wiki server の Provider refresh による token family 失効の修正（2026-12-27） |
| [2026-12-25-folio-daily-attributes-template.md](records/2026-12-25-folio-daily-attributes-template.md) | デイリー属性・テンプレート展開エンジン（FR-56・FR-58）（2026-12-25） |
| [2026-12-25-folio-query-composition.md](records/2026-12-25-folio-query-composition.md) | `!{{ query }}` 合成ブロックのパース・評価・Live Preview（FR-57・D-36）（2026-12-25） |
| [2026-12-25-folio-data-layer.md](records/2026-12-25-folio-data-layer.md) | Folio の保存 worker・C-8 サーバ契約・購読（W-4）（2026-12-25） |
| [2026-12-24-folio-nested-embed-variant1-and-mock-sync.md](records/2026-12-24-folio-nested-embed-variant1-and-mock-sync.md) | ネスト埋め込み Variant 1 改の実装と正本モック・トークン・ドキュメント同期（2026-12-24） |
| [2026-12-24-folio-interpreter-fold.md](records/2026-12-24-folio-interpreter-fold.md) | Interpreter 結果の折りたたみ対応（2026-12-24） |
| [2026-12-24-folio-remove-legacy-shell.md](records/2026-12-24-folio-remove-legacy-shell.md) | 旧シェル削除と Folio 既定化（2026-12-24） |
| [2026-12-24-folio-neovim-palette-command.md](records/2026-12-24-folio-neovim-palette-command.md) | コマンドパレットの「Neovim で開く」（2026-12-24） |
| [2026-12-24-folio-palette-create-and-copy.md](records/2026-12-24-folio-palette-create-and-copy.md) | パレットの作成行併記とページコピー2種（2026-12-24） |
| [2026-12-24-folio-tree-sitter-syntax.md](records/2026-12-24-folio-tree-sitter-syntax.md) | コードハイライトの Tree-sitter 置換と独立 SyntaxPalette（2026-12-24） |
| [2026-12-24-folio-tree-sitter-unified-pipeline.md](records/2026-12-24-folio-tree-sitter-unified-pipeline.md) | Tree-sitter ハイライトの単一パイプライン化と Nix 対応（2026-12-24） |
| [2026-12-24-folio-calendar-option-d-and-audit-fixes.md](records/2026-12-24-folio-calendar-option-d-and-audit-fixes.md) | カレンダー案Dの実装、トークン分離・定数化・監査修正（2026-12-24） |
| [2026-12-24-folio-palette-home-and-calendar-mocks.md](records/2026-12-24-folio-palette-home-and-calendar-mocks.md) | `Ctrl+K` ホームコマンド、ネスト埋め込み Variant 1 改、カレンダー今日/選択/ドット分離3案（2026-12-24） |
| [2026-12-24-folio-tab-close-and-nested-variants.md](records/2026-12-24-folio-tab-close-and-nested-variants.md) | タブ閉じる右端揃え、カレンダードット仕様確認、ネスト埋め込み背景なし＋左ブラケット Variant 1/2（2026-12-24） |
| [2026-12-24-folio-desktop-lucide-embeds.md](records/2026-12-24-folio-desktop-lucide-embeds.md) | Lucide 移行、カレンダー復帰ボタン、pending/未解決埋め込みの確定とネスト再検討（2026-12-24） |
| [2026-12-24-folio-desktop-ui-feedback-2.md](records/2026-12-24-folio-desktop-ui-feedback-2.md) | 実UIフィードバック第2弾の調査と修正、Elyx 叩き台（2026-12-24） |
| [2026-12-23-folio-desktop-ui-feedback.md](records/2026-12-23-folio-desktop-ui-feedback.md) | Folio Desktop の実UIフィードバックによる磨き込み（2026-12-23） |
| [2026-12-23-folio-desktop-mock-audit.md](records/2026-12-23-folio-desktop-mock-audit.md) | Folio Desktop のモック更新と監査ループ（2026-12-23） |
| [2026-12-22-folio-desktop-integrated-review.md](records/2026-12-22-folio-desktop-integrated-review.md) | Folio Desktop 統合レビューで見つかった不具合の修正（2026-12-22） |
| [2026-12-22-folio-desktop-w12.md](records/2026-12-22-folio-desktop-w12.md) | Folio Desktop の複数ウィンドウと本文バッファ（W-12）（2026-12-22） |
| [2026-12-22-folio-desktop-unlink.md](records/2026-12-22-folio-desktop-unlink.md) | Folio Desktop の埋め込みのリンク解除（2026-12-22） |
| [2026-12-22-folio-desktop-list-controls.md](records/2026-12-22-folio-desktop-list-controls.md) | Folio Desktop の箇条書きガター・折りたたみ・タスクリスト・インデントガイド（2026-12-22） |
| [2026-12-22-folio-desktop-ime-delete-attachments.md](records/2026-12-22-folio-desktop-ime-delete-attachments.md) | Folio Desktop の IME preedit 抑制・ブレイクアウト・削除確認・添付画像（2026-12-22） |
| [2026-12-22-folio-desktop-elyx-comparison.md](records/2026-12-22-folio-desktop-elyx-comparison.md) | Folio Desktop の Elyx モック比較とデザイン寄せ（2026-12-22） |
| [2026-12-22-folio-desktop-interpreter.md](records/2026-12-22-folio-desktop-interpreter.md) | Folio Desktop の Interpreter 表示と再実行（2026-12-22） |
| [2026-12-22-folio-desktop-link-dialog-info.md](records/2026-12-22-folio-desktop-link-dialog-info.md) | Folio Desktop の同名リンク正規化と `Ctrl+I` の情報ポップアップ（2026-12-22） |
| [2026-12-22-folio-desktop-embed-edit-fonts.md](records/2026-12-22-folio-desktop-embed-edit-fonts.md) | Folio Desktop の埋め込みのその場編集とフォント（IBM Plex Sans JP / Monaspace Argon）（2026-12-22） |
| [2026-12-22-folio-desktop-home-links-palette.md](records/2026-12-22-folio-desktop-home-links-palette.md) | Folio Desktop のホーム・本文下のリンクと2-hop・コマンドパレット・日付オーバーレイとカレンダー（2026-12-22） |
| [2026-12-22-folio-desktop-conflicts.md](records/2026-12-22-folio-desktop-conflicts.md) | Folio Desktop の競合検出と下書きの扱い（2026-12-22） |
| [2026-12-22-folio-desktop-links-title.md](records/2026-12-22-folio-desktop-links-title.md) | Folio Desktop の本文リンクの遷移とタイトル編集（2026-12-22） |
| [2026-12-22-folio-desktop-embeds.md](records/2026-12-22-folio-desktop-embeds.md) | Folio Desktop の埋め込み表示（キャップ・深さ・解決キャッシュ）（2026-12-22） |
| [2026-12-22-folio-desktop-code-block.md](records/2026-12-22-folio-desktop-code-block.md) | Folio Desktop のコードブロックの表示（言語ラベル・行番号・コピー・ソース編集）（2026-12-22） |
| [2026-12-22-folio-desktop-autosurround.md](records/2026-12-22-folio-desktop-autosurround.md) | Folio Desktop の auto-surround（2026-12-22） |
| [2026-12-22-folio-desktop-foundation.md](records/2026-12-22-folio-desktop-foundation.md) | Folio Desktop 作り直しの土台（環境修正・編集面の実証・新シェル）（2026-12-22） |
| [2026-12-22-folio-android-indent-guides.md](records/2026-12-22-folio-android-indent-guides.md) | Folio Android の破線インデントガイドの位置と存在感（2026-12-22） |
| [2026-12-21-folio-desktop-rework.md](records/2026-12-21-folio-desktop-rework.md) | Folio Desktop の作り直しの設計（2026-12-21） |
| [2026-12-21-code-audit.md](records/2026-12-21-code-audit.md) | コード監査（第2回、2026-12-21） |
| [2026-12-20-code-audit.md](records/2026-12-20-code-audit.md) | コード監査と健全性チェック（2026-12-20） |
| [2026-12-20-mote-android-responsiveness.md](records/2026-12-20-mote-android-responsiveness.md) | Mote Android の操作の反応（2026-12-20） |
| [2026-12-20-release-0.3.0.md](records/2026-12-20-release-0.3.0.md) | 0.3.0 のリリース（2026-12-20） |
| [2026-12-19-mote-search-blank-dismiss.md](records/2026-12-19-mote-search-blank-dismiss.md) | Mote Android の空の検索欄からフォーカスを外したときの復帰（2026-12-19） |
| [2026-12-19-mote-snooze-time-picker.md](records/2026-12-19-mote-snooze-time-picker.md) | Mote Android のスヌーズ時刻選択を標準 Material 3 の時刻ピッカーに変更（2026-12-19） |
| [2026-12-19-mote-url-preview.md](records/2026-12-19-mote-url-preview.md) | Mote Android・HUD の URL リンク表示と OGP プレビューカード（2026-12-19） |
| [implementation-review.md](records/implementation-review.md) | 実装レビューの台帳（`R` 番号の正本） |
| [2026-12-13-folio-android-feedback-triage.md](records/2026-12-13-folio-android-feedback-triage.md) | Folio Android に受けたフィードバックの整理と作業範囲（2026-12-13） |
| [2026-12-14-folio-android-followup.md](records/2026-12-14-folio-android-followup.md) | Folio Android の追加フィードバック整理（2026-12-14） |
| [2026-12-15-folio-android-feedback.md](records/2026-12-15-folio-android-feedback.md) | Folio Android フィードバックの理解と対応（2026-12-15） |
| [2026-12-17-folio-android-feedback.md](records/2026-12-17-folio-android-feedback.md) | Folio Android フィードバックの理解と対応、Scrapbox 表の対応（2026-12-17） |
| [2026-12-17-folio-android-display-fixes.md](records/2026-12-17-folio-android-display-fixes.md) | 同名リンク選択、読み取り面の統一、未作成リンク、接続帯、タップ領域の対応（2026-12-17） |
| [2026-12-17-folio-android-toolbar-motion-and-guides.md](records/2026-12-17-folio-android-toolbar-motion-and-guides.md) | 編集バーの詰め込み、下部バーの遷移、fold の左ガター、破線インデントガイド、自動スクロールの遅延（2026-12-17） |
| [2026-12-17-folio-cached-basis-and-connection.md](records/2026-12-17-folio-cached-basis-and-connection.md) | キャッシュ・下書きの古い編集元による単一端末の競合と、接続中のまま残る問題の調査（2026-12-17） |
| [2026-12-13-mote-hud-draft-resume.md](records/2026-12-13-mote-hud-draft-resume.md) | Mote HUD の Capture・返信の下書き保持と復元（2026-12-13） |
| [2026-12-12-folio-bullet-url-wrap.md](records/2026-12-12-folio-bullet-url-wrap.md) | Folio Android の箇条書き URL の折り返しと行間（2026-12-12） |
| [2026-12-09-mote-image-copy-and-hud-row-overflow.md](records/2026-12-09-mote-image-copy-and-hud-row-overflow.md) | Mote の画像コピーと HUD 長文行の描画（2026-12-09） |
| [2026-12-08-folio-sync-echo-and-resume.md](records/2026-12-08-folio-sync-echo-and-resume.md) | Folio Android の同期エコー・競合・復帰の調査（2026-12-08） |
| [2026-12-07-notes-import.md](records/2026-12-07-notes-import.md) | Scrapbox と Obsidian の一回限りの取込（2026-12-07） |
| [2026-12-06-mote-hud-cursor-and-row-height.md](records/2026-12-06-mote-hud-cursor-and-row-height.md) | Mote HUD のカーソル復帰・8時間の鮮度・行高の修正（2026-12-06） |
| [2026-12-02-folio-android-ux-follow-up.md](records/2026-12-02-folio-android-ux-follow-up.md) | Folio Android の操作と表示の一貫性、テスト中に見つかった Harmion Android・Mote Android の挙動（2026-12-02） |
| [2026-12-02-release-0.2.1.md](records/2026-12-02-release-0.2.1.md) | 0.2.1 のリリース（2026-12-02） |
| [2026-12-02-search-bodies-migration-and-mote-startup.md](records/2026-12-02-search-bodies-migration-and-mote-startup.md) | 検索本文インデックスの移行と Mote の起動画面（2026-12-02） |
| [2026-12-02-release-0.2.0.md](records/2026-12-02-release-0.2.0.md) | 0.2.0 のリリースとランナー起因の失敗（2026-12-02） |
| [2026-12-01-folio-android-ux-review.md](records/2026-12-01-folio-android-ux-review.md) | Folio Android の UI/UX・仕様適合の調査（2026-12-01） |
| [2026-12-01-folio-android-change-review.md](records/2026-12-01-folio-android-change-review.md) | Folio Android の現行変更（core 分離・UI 調整）のレビュー（2026-12-01） |
| [2026-12-01-android-node-health.md](records/2026-12-01-android-node-health.md) | Android ノードの健全性・自動復旧と CI テスト範囲（2026-12-01） |
| [2026-12-01-adversarial-security-review.md](records/2026-12-01-adversarial-security-review.md) | core・harmiond・Worker・Android の敵対的セキュリティ／堅牢性レビュー（2026-12-01） |
| [implementation-progress.md](records/implementation-progress.md) | 2ノード同期までの実装記録 |
| [review.md](records/review.md) | 仕様との照合レビュー |
| [handoff-2026-11-20.md](records/handoff-2026-11-20.md) | 実用化改善の引継ぎ（2026-11-20） |
| [wiki-m0.md](records/wiki-m0.md) | Wiki M0 スパイクの記録 |

記録は消さない。判断は設計文書へ移し、記録には経緯だけを残す。新しい記録は `YYYY-MM-DD-<topic>.md` で足す。

## assets

画像・設計ソース。[assets/README.md](assets/README.md) を参照。

## 規約

1. **1トピック1ファイル。** 実装状況は `status.md` に集約し、コードの README と二重管理しない。
2. **先頭4行は `状態` / `対象` / `最終更新` / `正となる実装`。** 片方だけ直せない状態を作らない。
3. **計画は実装したら状態を書き換える。** 実装済みになった計画は `実装済み` にし、判断の経緯だけ `records/` へ送る。
4. **リンクは相対パス。** 移動したら `perl scripts/check-doc-links.pl` を通す。
5. **`Phase` を使わない。** 番号は roadmap の ID に一本化する。

## 再編の履歴

2026-11-28 にフラットな `docs/*.md` から `core/` `apps/` `ops/` `records/` `assets/` へ移動した。旧パスからの主な対応:

| 旧 | 新 |
|---|---|
| `docs/specification.md` | `docs/core/requirements.md` |
| `docs/implementation-review.md` | `docs/records/implementation-review.md` |
| `docs/implementation-handoff.md` | `docs/records/handoff-2026-11-20.md` |
| `docs/android-node.md` | `docs/apps/node/requirements.md` |
| `docs/mote-phase3.md` | `docs/apps/mote/voice.md` |
| `docs/wiki-implementation-status.md` | `docs/apps/folio/status.md` |
| `docs/ui-copy-audit.md` | `docs/ops/ui-copy.md` |
| `docs/harmion-admin-design.md` | `docs/ops/admin.md` |
| `docs/*.png` | `docs/assets/{mote,wiki,admin}/` |
| `docs/*.fig`, `docs/*.html` | `docs/assets/source/` |

2026-11-30 に Folio の要件・設計・実装状況を突き合わせ、実装状況を [apps/folio/status.md](apps/folio/status.md) に集約した。要件の古い決定（GUI を編集面にしない、ローカル検索索引、タグ属性など）は roadmap の決定に合わせて改訂した。

2026-12-19 に現状とのずれを整理した。実装計画に追い越された `apps/mote/desktop.md`、古い実装メモ `core/notes.md`、実行内容が workflow に移って古くなった `ops/ci-plan.md` を索引から外して削除した。Mote の検索 UI（M-3）、URL プレビュー、実スヌーズ、同期フロンティアなど直近の実装を各文書へ反映し、保留中の音声検証は記録として残した。
