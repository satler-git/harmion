# Folio Desktop の作り直し（2026-12-21）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-21
正となる実装: [design.md](../apps/folio/design.md)、[mockups/folio-desktop](../../mockups/folio-desktop)

## 1. 発端

所有者の判断は「Folio Android はほぼ完成したので Desktop を追いつかせる」だった。あわせて、既存の Desktop の UI/UX は手直しではなく**最初から作り直す**方針とした。この記録は、決定に至る経緯だけを残す。判断の内容そのものは [design.md](../apps/folio/design.md) を正とする。

## 2. 経緯

### 2.1 フレームワークの再評価

- **AntiWebUI を継続する。** 実機（niri + fcitx5）で同梱の `markdown_editor` を動かし、日本語 IME と Live Preview の描画に問題が無いことを確認した。エディタの土台が既にあり、表のセル編集と wiki 記法の decorate を足すだけで済む。
- **gpui**（Zed）は不採用とした。Live Preview のエディタが再利用可能な形で存在せず、バッファ・行マップ・装飾をゼロから書くことになる。
- **Tauri** は不採用とした。WebKitGTK の IME に未修正の上流バグが残り、こちらで直せないリスクを抱えるため。

不採用の理由と既知の穴（AT-SPI ブリッジ、private な見出しアンカー、メディアクエリ・Grid の不在、テーマトークンの不在）は [design.md](../apps/folio/design.md) §2 に書いた。

### 2.2 Elyx を設計の正本にする

画面の正本を Elyx のモック（[mockups/folio-desktop](../../mockups/folio-desktop)）に置き、設計文書は判断と規則を持つ形にした。モックは本文・ホーム・パレット・カレンダー・リンク領域・埋め込み・添付・Interpreter・インスペクタ・ダイアログ・選択を画面単位で持つ。本文テキストの正本をどこに置くかは [text-buffer.md](../apps/folio/text-buffer.md) を正とした。

### 2.3 所有者のフィードバック3回

1. **視覚階層と情報量の削減。** 常設クロームをやめ、階層を枠線ではなく面の明度差で作る方向にした。
2. **タブの出し分け・パレット・リンク領域・埋め込み。** タブが1枚のときの上端の出し分け、`Ctrl+K` の1本のリスト、本文下に一本化したリンク領域、埋め込みのキャップと閉じ線を決めた。
3. **ホームの密度・リンクの横並び・パレットの固定アクション廃止。** ホームのカード寸法とフェード、直リンクとバックリンクのフラットな混在、パレットの固定アクションをやめて検索時だけ出す設定を決めた。

### 2.4 配色とフォント

配色を OKLCH で再設計した（21トークン、低彩度ダーク、本文と主要 UI は AA 4.5:1 以上）。本文は IBM Plex Sans JP、コードは Monaspace Argon に決めた。比較用に色相 `slate` も登録した。

### 2.5 未決事項の決着

未決だった項目（アクセシビリティの当面の扱い、`wiki/workspace` を採らないことなど）を決着させ、判断はすべて [design.md](../apps/folio/design.md) へ移した。作業項目の ID と完了条件は [roadmap.md](../roadmap.md) を正とする。

## 3. 途中で見つかった実装上の注意

Elyx と実装を触るなかで分かった、作り直しでも効く注意を残す。

- Elyx の `strikethrough` はレンダラが描かない。取り消し線は frame で引く。
- `padding` だけを持ち `layout` を指定していない frame は padding が効かない。
- `oklch()` は `oklch(L%, C, Hdeg)` の形で書く。
- `overflow` の値は `.clip` / `.visible` / `.scroll` の3つ。

## 4. 環境の不具合

`flake.nix` の `LD_LIBRARY_PATH` に wayland が無いため、`wayland-client` の dlopen が失敗する。**現行の Desktop は X11（Xwayland）で動いており、ネイティブ Wayland では起動しない。** 作り直しの前に環境を直す必要がある。

## 5. 未着手であること

実装はまだ始めていない。次の着手は、実証（`text_editor` の `LineLook` で wiki 記法の decorate と表のセル編集を動かす）と環境修正（ネイティブ Wayland での起動）である。その後の順序は [design.md](../apps/folio/design.md) §11 に書いた。

## 6. 参照

- 設計（正本）: [design.md](../apps/folio/design.md)
- 本文バッファ: [text-buffer.md](../apps/folio/text-buffer.md)
- 実装状況: [status.md](../apps/folio/status.md)
- 計画と決定: [roadmap.md](../roadmap.md)
