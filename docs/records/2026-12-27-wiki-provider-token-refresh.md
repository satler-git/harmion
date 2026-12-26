# Wiki server の Provider refresh が token family を失効させる不具合（2026-12-27）

`harmion-update --from-local . --restart --systemd` の後で `wiki-server status` が
`Os { code: 2, kind: NotFound }`（ソケット未作成）になった。原因は node の認証ではなく、
`wiki-server` 内の複数コンポーネントによる refresh token の使い方だった。

## 原因

- `ProviderLoop` は起動時に複製した `Credentials` を持ち、再接続時にそれをそのまま使い続けていた。その間、`NodeAdapter` は別の refresh token を使って更新後の組を `credentials.json` へ保存する。
- node は refresh token を使用ごとに回転し、消費済みの token を猶予期間（120秒）より後に再提示されると盗用とみなし、token family 全体を失効させる。
- そのため node の再起動後に Provider が古い refresh token を提示し、family が失効した。以後は正しいディスク上の資格情報でも `invalid_grant` となり、`wiki-server` は起動できなくなっていた。

## 修正

- `auth::refresh_gate` を node backend・subscription pump・Provider attach loop の共通ゲートにした（[auth.rs](../../apps/wiki-server/src/auth.rs)）。
- Provider loop は再接続のたびにゲート内で `credentials.json` を読み直し、必要なときだけ refresh して保存する。401 のときも、他コンポーネントが既に回転していればディスク上の access token を採用し、消費済み refresh token を再提示しない（[provider_loop.rs](../../apps/wiki-server/src/provider_loop.rs)）。
- `provider_reloads_credentials_rotated_on_disk` を追加した。

## 検証

`cargo nextest run -p harmion-wiki-server --locked --no-fail-fast`（148 passed）、
`cargo clippy -p harmion-wiki-server --all-targets --locked -- -D warnings`、
`cargo fmt --all` が成功した。

既に失効した family はコードでは復旧できない。`wiki-server connect --node ...` と
所有者による `harmion connect approve ... --replace` で再接続する必要がある。
