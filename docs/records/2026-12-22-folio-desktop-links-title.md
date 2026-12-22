# Folio Desktop の本文リンクとタイトル編集（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)、[apps/wiki-server](../../apps/wiki-server)

## 1. 変更

本文リンクの遷移とタイトル編集（FR-09）を 1da7cef で入れた。

### 1.1 リンクの操作

- 描画済みの本文リンクは、通常クリックで現在のタブに開く。
- `Ctrl`/`Cmd`＋クリックは同じウィンドウの裏タブに開き、フォーカスを奪わない。
- `Shift`＋クリックは新しいウィンドウに割り当てるが、ウィンドウごとの `ViewState` 分割（W-12）まで意図的な何もしない状態にした。
- 中クリックは結び付けていない。AntiWebUI が中押しで X11 のプライマリ選択を貼り付けるため、中クリックの遷移は D-52・[design.md](../apps/folio/design.md) §3・[requirements.md](../apps/folio/requirements.md) §8.1 で既知の逸脱として扱う。

### 1.2 解決

- `[[id:...]]` は id（フラグメントを除く）で解決する。
- `[[title]]`・`[[title|label]]` はタイトルまたは別名で解決する。対象はページだけ。
- 未解決のタイトルリンクはページを作成して開く（Android のタップで作る動作に合わせる）。作成に失敗したらホストの本文を変えず「リンク先を作成できません」と出す。
- 同名の候補がある場合は、抜粋だけを出す選択オーバーレイを開く。並びは作成が古い順（同時刻は Content ID 昇順、D-58）。キーボード（`↑`/`↓`/`Enter`/`Esc`）とスクリムを閉じ込め、閉じるとエディタへフォーカスを戻す。
- `Summary.created` を [apps/wiki-server/src/model.rs](../../apps/wiki-server/src/model.rs) と GUI の wire 型に追加した。古い payload では空文字になる。

### 1.3 タイトル編集

- タイトルは本文の上に常に表示される編集欄（30px の表示サイズ）にした。`Enter` またはフォーカス喪失で確定し、`update_meta` を呼ぶ。
- 本文の最初の非空行が正確に `# <旧タイトル>` のときは、同じ確定で本文の見出しも書き換える（1回の undo で戻る）。見出しを書き換えた保存が返した revision でメタデータを更新する。
- 空のタイトルは拒否する。失敗時は前のタイトルと入力中の下書きを残して短いメッセージを出す。revision が競合したら revision を更新し、次の確定で成功できるようにする。

## 2. 確認

- `harmion-wiki-gui`: 87 passed / 1 skipped。
- `harmion-wiki-server`: 68 passed。

## 3. 残り・既知の逸脱

- `Shift`＋クリックの新しいウィンドウは W-12 のウィンドウごとの `ViewState` 分割まで保留（今は何もしない）。
- 中クリックは X11 のプライマリ選択の貼り付けに任せる（AntiWebUI の動作。D-52 からの逸脱）。
- 同名リンク選択の「今後もこのページを開く」チェックボックスはまだ無い。
- タイトルと本文の H1 の同期は、本文の最初の非空行が正確に `# <旧タイトル>` のときだけ。

## 4. 参照

- 実装状況: [status.md](../apps/folio/status.md) §3
- 設計: [design.md](../apps/folio/design.md) §3
- 要件: [requirements.md](../apps/folio/requirements.md) §8.1
- 計画と決定: [roadmap.md](../roadmap.md)（D-52・W-11）
