# Folio Android の箇条書き URL の折り返しと行間（2026-12-12）

状態: 記録 / 対象: Folio Android / 最終更新: 2026-12-12
正となる実装: [android/folio](../../android/folio)

## 指摘

ページ本文で、URL を箇条書きの項目にすると見た目が崩れる。RSKKey の
`- 使うComponent` の下に 2 つの URL をネストした箇条書きで、マーカーの
ドットだけが行の先頭に残り、URL が 1 行下のインデント位置から始まっていた。
文字を大きくしていると 2 項目とも同じ崩れ方をする。

## 再現

ノードの `search_bodies` に残っている RSKKey の本文をそのまま使い、
エミュレータの購読キャッシュへ入れて Folio Android で開いた。本文は次の形。

```
- 使う[[Component]]
  - https://wiki.resonite.com/Component:VirtualKey
  - https://wiki.resonite.com/Component:VirtualKeyboard
```

`VirtualKey` の項目は URL がマーカーの右に収まるため 1 行に収まり、
`VirtualKeyboard` の項目は 4 文字長いため URL が次の行へ送られ、ドットだけが
残った。本文サイズを Large にすると両方の項目でドットだけが残る。
読み取り専用で開いても本文はエディタのライブプレビュー（`EditorTextRun` →
`LivePreview`）で描かれるため、閲覧中にもこの崩れが出る。

## 原因

`LivePreview` は非カーソル行のリストマーカーを `"● "` として**本文と同じ
テキストの先頭**に置いていた。URL は途中に空白がない長い語なので、マーカーの
後ろに収まらない場合は、マーカーとの間の通常の空白が折り返し位置になる。
その結果、マーカーだけが 1 行目に残り、URL は折り返し行用のインデント
（`TextIndent.restLine`）から始まる。行頭の縦ガイドもマーカーの行から
URL の行までを別々に覆うため、余計に崩れて見える。

## 修正

マーカーと本文の間の空白を改行不可の空白（U+00A0）にした。マーカーと最初の
語が 1 語として扱われるため、URL が収まらない場合は URL の途中（`/` の後など）で
折り返され、マーカーは必ず本文の 1 行目に残る。箇条書きと番号付きリストの
両方に適用する。

- 変更: [LivePreview.kt](../../android/folio/src/main/java/org/harmion/folio/LivePreview.kt)
- テスト: [LivePreviewTest.kt](../../android/folio/src/test/java/org/harmion/folio/LivePreviewTest.kt)
  に、マーカーが最初の語と分離しないことを確認するテストを追加した。

## 確認

- エミュレータ（Pixel 6 相当、1080×2400）で、同じ本文を本文サイズ Medium と
  Large で描いた。修正前は `VirtualKeyboard` の項目でドットだけが行頭に残り、
  修正後は双方とも `● https://…` の形で 1 行目が始まり、続きは URL の開始位置に
  揃った。
- `nix develop .#android --command bash -lc 'cd android && gradle :folio:testDebugUnitTest'`
  は 250 件通過。

## 残っていること

箇条書きの項目間には、修正後も 1 行分の余白が残る（4 論理行が 8 レイアウト行に
なっていた）。原因は、行ごとに付ける `ParagraphStyle` の範囲が行末の改行を含む
ため、現在の Compose（BOM 2026.11.01）が段落スタイルの境界に空行を 1 行足す
こと。これは URL だけの問題ではなく、引用の行間が広いという既存の指摘
（[2026-12-02 のフォローアップ](2026-12-02-folio-android-ux-follow-up.md)）とも
同じ挙動である。行ごとのインデントを `ParagraphStyle` で表す限り避けにくく、
閲覧を `DocumentBody` にするか、Compose 側の回避策を別に検討する必要がある。

## 追記: 箇条書きの行間（2026-12-12）

前節の「残っていること」を解消した。項目間に残っていた 1 行分の空行は、
行ごとの `ParagraphStyle` が行末の改行を含むためだった。

`MultiParagraphIntrinsics` は `ParagraphStyle` の範囲ごとに
`normalizedParagraphStyles` でテキストを切り出し、範囲ごとに独立した
`ParagraphIntrinsics` を作る。範囲の文字列が `\n` で終わると、Android の
レイアウトはその末尾にもう 1 行（空行）を足す。4 論理行が 8 レイアウト行に
なっていたのはこれが理由で、URL だけでなく引用・見出しにも同じ余白が出ていた。

修正では、変換後のテキストから改行を取り除き、**1 行 = 1 段落**にした。

- 各行の末尾にゼロ幅のアンカー（U+2060）を置き、元の改行 1 文字と 1:1 で
  置き換える。行末のカーソルはアンカー（＝その行の末尾）に残る。
- 行の内容とアンカーに `ParagraphStyle` を付け、段落の境界を改行の代わりに
  する。箇条書き・引用・見出しのインデントと行高は従来どおり段落に付く。
- 本文が改行で終わる場合の最終空行は、文字を足さず**長さ 0 の段落**
  （`ParagraphStyle` の空範囲）で表す。カーソルはこの空行に置ける。
- 改行を持たない素の行にも空の `ParagraphStyle` を付け、1 行ごとに段落を
  分ける。連続する素の行が 1 段落に結合されない。

変換後のテキストを読む箇所も合わせた。`EditorTextRun.reportVisibleLine` は
改行を前提にせず、可視範囲のレイアウト行をたどって最初の非空行を抜き出し、
アンカーを除く。

### 確認

- エミュレータ（1080×2400、本文サイズ Large）で RSKKey の本文を実際の
  `EditorTextRun` に通した。ネストした URL の項目は空行を挟まず、URL は
  `/` の後で折り返し、折り返し行は URL の開始位置に揃う。縦ガイドは
  同深度の項目間で途切れない。
- 行末のカーソルはその行の末尾に表示され、入力した文字は行末に入る。
  空行と最終空行のカーソル・入力も確認した。
- 見出しと引用（2 行）の描画、折りたたみ（`…`）の描画を確認した。
- `onVisibleLine` が最初の可視行（アンカーを除く）を返すことを確認した。
- `nix develop .#android --command bash -lc 'cd android && gradle :folio:testDebugUnitTest'`
  は 254 件通過。

### 残っていること

- 変換後のテキストは 1 行につき 1 段落になる。以前より段落数が増えるため、
  非常に長いページでの計測・IME の追従は別に確認する。
- 変換後のテキストに改行がないことを前提にするコードが増えないよう、
  変換結果を読む箇所は `EditorTextRun` に閉じている（現状は
  `reportVisibleLine` のみ）。
