# Wiki 接続の取り下げと TUI 承認の Provider 置き換え（2026-12-27）

`wiki-server connect` の中断と、管理 TUI の承認受信箱に残る古い項目を修正した。

## 変更

- `wiki-server connect` は Ctrl-C とタイムアウトのとき、`request_secret` 付きの
  `connect-cancel` で保留中の接続要求を取り下げる。2秒で打ち切り、旧ノードが
  取り下げに非対応でも待たずに終了する（[connect.rs](../../apps/wiki-server/src/connect.rs)）。
- 接続成立後、新しい資格情報を保存する前に前のアプリの grant を失効させる
  （`revoke-self`）。再接続のたびに古いアプリと承認済み Provider が残らないようにした。
- 管理 TUI の承認受信箱には `pending` の Provider だけを表示し、`superseded` を
  承認待ちとして扱わない。`superseded` は node 側でも承認できない。
- 接続または Provider の承認で同名の承認済み Provider があるとき、確認画面に
  置き換えを明示し、`replace: true` を送る。
- 保留中の接続要求は従来どおり node が15分で失効させる。`superseded` の登録は
  履歴として DB に残るが、承認対象ではない。

## 検証

```sh
nix develop --command cargo nextest run -p harmion-wiki-server -p harmion --locked --no-fail-fast
nix develop --command cargo clippy -p harmion-wiki-server -p harmion --all-targets --locked -- -D warnings
```

196 passed。Ctrl-C・タイムアウトの取り下げ、前のアプリの失効、TUI の
`superseded` 非表示と `replace` 受け渡しのテストを追加した。
