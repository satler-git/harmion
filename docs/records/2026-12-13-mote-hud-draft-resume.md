# Mote HUD の下書き保持

状態: 記録
対象: Linux デスクトップの Mote HUD（[mote-hud](../../apps/mote-hud)）
最終更新: 2026-12-13
正となる実装: [apps/mote-hud/src/main.rs](../../apps/mote-hud/src/main.rs)

利用者から、Capture と返信を一度閉じても書きかけを残して続きから書けるようにしてほしいという指摘があった。さらに、入力シートを開いたまま HUD を閉じたときは、次の召喚でそのシートを開いてほしいという指摘もあった。実装と niri 上の実画面で確認した。

## 指摘

- Capture シートと返信シートを `Esc` で閉じると、書いた本文が消える。次に開いたとき前回の続きから書けない。
- 入力シートを開いたまま `toggle` で HUD を閉じると、次に開いたとき一覧だけが出る。閉じる前のシートを下書き入りで開いてほしい。

## 変更

- 未確定の本文を `hud-draft.json` に持つ。Capture は 1 件、返信は返信先の Capture ID ごとに 1 件（`replies`）。同じ Capture への返信は上書きし、別の Capture の draft には使わない。[`Drafts`](../../apps/mote-hud/src/main.rs#L265)
- 入力のたびに書き、シートを開くときに復元する。送信したときと、入力を空にしたときに消す。[`DraftStore::record`](../../apps/mote-hud/src/main.rs#L425)・[`compose_sheet`](../../apps/mote-hud/src/main.rs#L4890)
- 入力のあるシートが開いている間は、その種類を `resume` として同じファイルに残す。Capture のシートを開いたとき、返信を開いたとき、本文を入力したときに書き、シートを閉じたときと送信したときに消す。[`open_capture`](../../apps/mote-hud/src/main.rs#L607)・[`open_reply`](../../apps/mote-hud/src/main.rs#L621)・[`close_capture`](../../apps/mote-hud/src/main.rs#L614)・[`close_reply`](../../apps/mote-hud/src/main.rs#L630)
- `toggle` と `open` の召喚では、`resume` があれば一覧の上に同じシートを開く。`open <id>` は指定された詳細を優先し、シートを開かない。
- ファイルは既存の cursor と同じ扱いにする。`MOTE_STATE_DIR` を尊重し、0600、temp + rename。バージョン違いや壊れたファイルは無視する。[`load_drafts`](../../apps/mote-hud/src/main.rs#L1108)・[`save_drafts`](../../apps/mote-hud/src/main.rs#L1130)・[`write_private_file`](../../apps/mote-hud/src/main.rs#L981)
- 一時ファイルの書き込みは、cursor と draft で同じ関数に寄せた。

## 確認

- `cargo test -p mote-hud` は 32 件通過。draft の寿命、Capture と返信の分離、返信先ごとの分離、`resume` の条件、ファイルの往復と古い項目の破棄を追加した。
- `cargo clippy -p mote-hud --all-targets -- -D warnings` は警告なし。`cargo fmt --all` も通る。
- 実画面で、Capture に `draft test 123` と入力すると `hud-draft.json` に本文が書かれ、一覧の `i` から開くシートと `--capture` のシートの両方で閉じて開き直すと本文が復元されることを確認した。
- 返信は、一覧の `Ctrl+K` から返信を開いて入力し、閉じて開き直すと同じ引用と本文で復元された。`Ctrl+Enter` で保存すると draft が消え、スプールに返信の request が残ることを確認した。
- 入力シートを開いたまま `close` し、`toggle` で開き直すと、`resume me` 入りの Capture シートが開いた。返信でも `auto reply` 入りの返信シートが同じ引用で開いた。`Esc` でシートだけを閉じた後は、次の召喚で一覧が開いた。
- 保存後も draft が消えないように見える操作があったが、再現したところ `Ctrl+Enter` が入力欄に届いていなかっただけで、届いた場合は消えていた。

## 残っていること

- 実キーボードでの IME preedit の目視（従来からの残り）。
