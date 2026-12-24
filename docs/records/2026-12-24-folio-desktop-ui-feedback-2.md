# 2026-12-24 実UIフィードバック第2弾（調査・修正・Elyx 叩き台）

## 依頼と範囲

実UIスクリーンショットのフィードバックを受け、A 調査（フォント実ロード・アイコン棚卸し・仕様確認）、B 確定修正（埋め込み・タブ・パレット・カレンダー・ダイアログ/ライトボックス・インスペクタ）、C 実装前の Elyx 叩き台（ネスト埋め込み、pending 添付、未解決/参照不可埋め込み、各2案）を行った。シンタックスハイライトの Tree-sitter 置換・別スキーム化と Interpreter 本体は後続フェーズへ保留。実装・ドキュメントをコミットし、C のドラフト .elyx とスクリーンショットは未コミットで残す。

## A 調査

- **フォント**: `fonts()` は sans="IBM Plex Sans JP"、mono="Monaspace Argon"。family "IBM Plex Sans JP" には同梱の Regular（4,234,536B, weight 400）と SemiBold（4,378,004B, weight 600）の2フェイスだけが入り、`shape_glyphs` は NORMAL を Regular、SEMIBOLD を SemiBold の blob に解決、日本語・英数字ともフォールバックなし、合成 bold なし。Monaspace Argon は1フェイス（354,716B）でコード/等幅の shape が同じ blob。Bold(700) は未同梱（現状 BOLD 指定なし）。`display()` の Noto Serif CJK JP は旧シェル専用で Folio では未使用。`build.rs` は `WIKI_*` 環境変数が設定されたビルドでのみ同梱する。
- **アイコン**: `--folio-shell` の `folio.rs` / `editor_proof.rs` / `folio_cards.rs` で描画される記号（タブ ×・+、カレンダー < >、警告、インスペクタ/ダイアログ/ライトボックスの ×、チェックボックス、コピー、メニュー、開く、並び替え、削除、検索、戻る/進む、画像プレースホルダ等）はすべて `icon(icons::...)`。実体は `anti-webui-symbols-outlined` の1アイコン=1専用フォントのグリフを `text(symbol.ch)` で描く方式で、SVG パスではない。テキスト文字・絵文字で描いている記号は0（`#` の見出しマーカー、折りたたみの「 …」、区切り「·」「—」、テスト入力の絵文字は除く）。design/status の「SVG」という記述を実態に合わせた。SVG への切替は別途要否判断。
- **raw コードペイン**: `proof_layout`（`--line-look-proof` の snapshot/App とテスト）だけに出る撮影用ハーネスで、`--folio-shell` の本番経路には出ない。
- **埋め込み折りたたみ**: `collapsed` Signal の即時切替のみで、アニメーション・遅延はない。
- **`⋯` メニュー**: B の仕様確定に合わせ、解決済み埋め込みは「ページで開く」「リンク解除」の2項目（編集なし）。Interpreter は「参照をコピー」「リンク解除」、未解決非 Interpreter は「参照をコピー」「リンク解除」。
- **長文カードのフェード**: テキストのみカードの抜粋を8倍にしたサンプルで、オーバーフロー時のみコンテンツ下端（カード下端-18px）に26pxフェードが現れ、短文カードには出ないことを確認（`.shots/round2/b-a3-home-long-fade.png`）。

## B 修正

1. 埋め込み: 折りたたみ時は上キャップ下2隅も角丸10px（4隅同角丸）。フォーカス時はキャップ背景を `accent-quiet` のみにし、全周枠・Escチップ・完了チェックを削除。深さ3も折りたたみシェブロンで畳める。`⋯` メニューから「編集」を削除し2項目に。
2. タブバー: 戻る/進むアイコンを有効=`text`・無効=`text-muted` に上げ視認性を改善。
3. パレット: 入力欄と候補の区切りを `hairline-strong` 1px に。選択行は枠線なしの `surface-hover` 面のみ。見出しジャンプの入力左を `#` テキストにし、候補行に `H1`/`H2`… の等幅ラベル（入れ子は28pxインデント）。
4. カレンダー: ヘッダを `‹` / 月ラベル（最小112px中央寄せ）/ `›` に整え、右上はテキスト「今日」（ラベル「今日に戻る」）。今日セルの数字行高1.0・ドット間隔3px。必要週数（5/6）だけを描きパネル高を316/362pxに可変。
5. ダイアログ/ライトボックス: 同名リンク選択は選択行のアクセント枠を外し、選択=`surface-hover`、非選択=`surface`、非選択hover=`surface-raised`。削除確認キャンセルは枠なしの `surface` ボタン。ライトボックスの閉じるを `right:24/top:40` に離し、`SCRIM_LIGHTBOX`（rgba(8,8,10,0.988)）で背面をほぼ隠す。
6. インスペクタ: 更新/作成はアイコンのないテキストのみ。`user.*` は箱なしの素の行。`PageInfo.created_at`/`updated_at`（UTCマイクロ秒）をローカル `YYYY-MM-DD HH:MM` に統一表示し、0/欠落時は旧 `created`/`updated` にフォールバック。wiki-server の `Content` に `created_at`（旧データ default 0、新規作成/保存で `now_micros()`）を追加し、`PageInfo` が両値を返す。

変更した設計文書: `docs/apps/folio/design.md`（§4/§5.2/§5.3/§5.4/§7/§9/§10.2/§10.3/§12）、`docs/apps/folio/status.md`、`docs/roadmap.md`。モック（`mockups/folio-desktop/screens/*.elyx`）は未追随。デザイン確定後に正本モックを更新する。

## C Elyx 叩き台（未実装・ドラフト）

`mockups/folio-desktop/drafts/` に下書きを作成し、`.shots/drafts/` に全6枚をレンダリング（`elyx diagnostics` はプロジェクト全体で errors 0 / warnings 0）。正本モック・トークン・既存アイコンは変更していない。

- `nested-embed-drafts.elyx`: `nestedEmbedOptionA`（面の明度差 4段＋左ガイド1本、段ごとの枠線と余分なパディングを削減）、`nestedEmbedOptionB`（同色面＋左4px `accent-quiet` レール1本、32pxタイトル行のコンパクト表示）。深さ3は折りたたみシェブロン＋`text-muted` タイトル＋淡い開くアイコン。
- `pending-unresolved-drafts.elyx`: `pendingAttachmentOptionA`（160px `code-bg` 帯に画像アイコン＋「読み込み中」）、`pendingAttachmentOptionB`（48px `surface-raised` 行に画像アイコン＋ファイル名＋「同期待ち」＋再読み込み）、`unresolvedEmbedOptionC`（キャップなし36px `surface` 1行、`unlink` アイコン＋対象名＋`⋯`）、`unresolvedEmbedOptionD`（40pxキャップ構造を保ち本文なし1行、警告アイコンなし、開く/`⋯` を淡く）。
- スクリーンショット: `.shots/drafts/nestedEmbedOptionA.png`, `nestedEmbedOptionB.png`, `pendingAttachmentOptionA.png`, `pendingAttachmentOptionB.png`, `unresolvedEmbedOptionC.png`, `unresolvedEmbedOptionD.png`。
- 承認後に実装し、正本モック（`embed.elyx` / `attachments.elyx`）と design を更新する。

## 検証

- `nix develop --command cargo nextest run -p harmion-wiki-gui -p harmion-wiki-server --offline --no-fail-fast`: 432 passed / 1 skipped（GUI 341 passed / 1 skipped、server 91 passed）。
- 追加テスト: 折りたたみ埋め込みの下角10px、フォーカス時背景 `accent-quiet` と Esc/チェック非表示、深さ3折りたたみ、メニュー2項目、カレンダー今日ボタン、`minute_label` の分表示、server `PageInfo.created_at/updated_at` 伝播。
- 撮影: `.shots/round2/` にB修正のアフター（15枚）とA3長文フェード（1枚）。一時撮影テストは削除済み。
