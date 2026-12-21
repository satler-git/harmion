# Folio Desktop の auto-surround（2026-12-22）

状態: 記録 / 対象: Folio Desktop GUI（作り直し） / 最終更新: 2026-12-22
正となる実装: [apps/wiki-gui](../../apps/wiki-gui)

## 1. 変更

新シェルと `--line-look-proof` が共有する `editor_view`（`apps/wiki-gui/src/editor_proof.rs`）に auto-surround を入れた（D-58、[design.md](../apps/folio/design.md) §5.2）。

- メインの本文エディタで選択があるとき、`*` / `` ` `` / `[` を入力すると、選択を `*sel*` / `` `sel` `` / `[[sel]]` で囲む。`Ctrl+B` は太字（`*sel*`）。
- カーソルは閉じ記号の内側へ畳む。日本語など複数バイト文字でも同じ。1回の undo で元に戻る。
- 選択が無いときは記号をそのまま入力する（`Ctrl+B` は何もしない）。
- 表セルなどメインエディタ以外の子エディタのキー入力では発動せず、メインエディタの選択も変えない。
- 新シェル（`--folio-shell`）と実証（`--line-look-proof`）の両方で、共有 `editor_view` 経由で動く。
- 制限: IME の確定経路は auto-surround を通らない。変換で確定した記号は文字として入る。

## 2. 確認

- `nix develop --command cargo nextest run -p harmion-wiki-gui --locked`: 45 passed、1 skipped。
- `cargo clippy` と `cargo fmt --check` はクリーン。
- テストは ASCII / 日本語の選択、3種の記号、`Ctrl+B`、カーソルの畳み込み、1回の undo、選択なしの文字入力、表セルのキー入力の分離を確認する。

## 3. 参照

- 実装状況: [status.md](../apps/folio/status.md) §3
- 設計: [design.md](../apps/folio/design.md) §5.2
- 計画と決定: [roadmap.md](../roadmap.md)（D-58、W-11）
