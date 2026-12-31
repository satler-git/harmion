# Linux: user service と日常運用

状態: 手順 / 対象: Linux native（harmiond / wiki-server / harmion-mcp）のユーザーサービスとバックアップ
最終更新: 2026-12-30
正となる実装: [deploy/systemd/harmion@.service](../../deploy/systemd/harmion@.service)、[deploy/systemd/harmion-wiki@.service](../../deploy/systemd/harmion-wiki@.service)、[deploy/systemd/harmion-mcp@.service](../../deploy/systemd/harmion-mcp@.service)、[deploy/backup/harmion-backup.sh](../../deploy/backup/harmion-backup.sh)

Linux の systemd **ユーザー**サービス用の任意の導入手順。リポジトリの
[harmion@.service](../../deploy/systemd/harmion@.service) と
[harmion-wiki@.service](../../deploy/systemd/harmion-wiki@.service) と
[harmion-mcp@.service](../../deploy/systemd/harmion-mcp@.service) を使う。以下の導入・停止・起動コマンドは
**所有者が内容を確認して自分で実行する手順**であり、ビルドや検証スクリプトは実行しない。
root、システム全体のサービス、独自ログイン基盤は必要ない。

## 配置と instance

- 実行ファイル: `~/.local/bin/harmiond`、`harmion`（管理TUI/CLIを含む）
- unit: `~/.config/systemd/user/harmion@.service`
- Wiki 用 unit: `~/.config/systemd/user/harmion-wiki@.service`
- MCP 用 unit: `~/.config/systemd/user/harmion-mcp@.service`
- MCP 用トークン: `~/.config/harmion/mcp-<instance>.env`（`HARMION_MCP_TOKEN`、0600）
- instance `main` のノード: `~/.local/share/harmion/main`
- サービス名: `harmion@main.service`、`harmion-wiki@main.service`、`harmion-mcp@main.service`

instance は `main` や `work` のような単純な英数字・ハイフン・アンダースコアの名前にする。
`/`、`.`、`..` や任意のパスを instance に渡さない。この template は systemd の `%h`
（ユーザーのホーム）と `%i`（instance）を使い、シェルや現在のディレクトリには依存しない。
既存ノードが別の場所にある場合、勝手に移動・コピーして起動せず、絶対パスを明示した
所有者用の unit に変更してから確認する。ノードディレクトリは所有者限定でなければならない。

## Release artifact の作成

リポジトリのルートで、開発用依存が利用できる環境から実行する。

```sh
cargo build --release --workspace
```

管理 Web アプリは廃止したため npm ビルドは不要。実行先と同じアーキテクチャ・互換ライブラリ環境でビルドし、別ホストでの動作は別途確認する。初期段階で汎用の静的バイナリ互換性は保証しない。

## 所有者による初回導入

初回の新規配置の例。既存の実行ファイル・unit がある場合は、上書き前に下の更新手順を読む。

```sh
umask 077
install -d -m 700 "$HOME/.local/bin" "$HOME/.local/share/harmion" \
  "$HOME/.config/systemd/user"
install -m 700 target/release/harmiond "$HOME/.local/bin/harmiond"
install -m 700 target/release/harmion "$HOME/.local/bin/harmion"
install -m 600 deploy/systemd/harmion@.service \
  "$HOME/.config/systemd/user/harmion@.service"

# 未作成の directory を指定する。既存ノードには init を実行しない。
"$HOME/.local/bin/harmiond" init "$HOME/.local/share/harmion/main"
```

既存クラスタへ追加する場合は `init` に `--cluster CLUSTER_ID` を指定する。
参加承認と `peer join`、iroh relay/discovery、OAuth の詳細は
[native の手順](native-quickstart.md#起動と参加)に従う。unit は保存済み設定を使う。
初期設定は n0 公開リレー・探索を使う開発用構成であり、本番の到達性保証ではない。
ブラウザ OAuth・管理 Web の CA 登録・管理 UI 自動起動は廃止した。管理は `harmion tui` / 管理 CLI を UDS で使う。

内容を確認した後、**所有者が任意で**ユーザーサービスを登録・起動する。

```sh
systemd-analyze --user verify "$HOME/.config/systemd/user/harmion@.service"
systemctl --user daemon-reload
systemctl --user enable --now harmion@main.service
systemctl --user status harmion@main.service
```

unit に初期化・復元・鍵生成の `ExecStartPre` はない。初期化忘れ、権限不正、鍵紛失、破損は
起動失敗のまま扱い、自動で新しい identity に置き換えない。直接起動した daemon とサービスを
同じノードで同時に動かさない。排他 lock により拒否される。

## ライフサイクルとログ

`Type=simple` は foreground daemon の開始を追跡するもので、ネットワーク到達性や
同期完了の readiness 通知ではない。異常終了時は5秒後に再試行し、60秒間に3回の開始制限を設ける。
設定不正を無制限の高速再起動で隠さない。原因を直した後、必要なら所有者が
`systemctl --user reset-failed harmion@main.service` を実行してから再起動する。

停止は SIGTERM を送り、最大60秒待つ。超過時は systemd の既定の強制終了処理へ進む。
正常停止や所有者の停止操作を `Restart=always` で打ち消す設定にはしない。
`UMask=0077` と `NoNewPrivileges=yes` を設定するが、同一OSユーザー内の悪意あるプログラムを
隔離する保証ではない。未検証の filesystem/network namespace 制限は追加していない。

```sh
journalctl --user -u harmion@main.service -n 100 --no-pager
"$HOME/.local/bin/harmion" --node "$HOME/.local/share/harmion/main" sync status
```

標準出力の公開登録・ready JSON と標準エラーの診断ログは journal に記録される。
credential、編集トークン、秘密鍵を unit の引数・環境変数・ログへ追加しない。
ログを他人に渡す場合は Node ID・接続情報などの公開メタデータも確認する。
`sync status` はローカル保存済みの観測を読み、ネットワーク同期を起こさない。
保存成功はローカル永続化、受領確認はそのPeerで過去に確認した保存、到達性は現在の接続状態であり別物。
Android が電池・ネットワークの都合で停止していても正常な運用であり、停止・退役を意味しない。

ユーザーサービスは通常ユーザーマネージャーの寿命に従い、ログアウト後は停止する場合がある。
このPCを常時稼働の複製にする場合は、所有者が端末の消費電力・ホストポリシーを確認した上で
linger を有効にする。

```sh
loginctl enable-linger "$USER"
loginctl show-user "$USER" -p Linger   # Linger=yes を確認
systemctl --user is-enabled harmion@main.service
```

linger を有効にしない場合、ログアウト後にサービスが停止することを正常な挙動として扱う。
Linux/Android 端末が常時稼働することを複製の成立条件にしない。

## Wiki server（Folio Desktop）

Folio Desktop、Neovim、`wiki-lsp` は `wiki-server` の Unix ソケット JSON-RPC に接続する。
`wiki-server serve --node` はノードの DB を直接読まず、`<node>/credentials.json` の
アプリ資格情報でローカル App API（HTTP over UDS）を使う。読み書き・購読・Provider の
attach はすべて通常のアプリ grant で行い、管理ソケットは使わない。

- unit template: [harmion-wiki@.service](../../deploy/systemd/harmion-wiki@.service)
- サービス名: `harmion-wiki@main.service`
- 起動順: `Wants=harmion@%i.service` / `After=harmion@%i.service`
- 再起動: `Restart=on-failure`（5秒後、`StartLimitIntervalSec=0` で打ち切らない）。
  ノードの起動待ち・接続認可の失効中は開始に失敗し続け、再接続して
  `credentials.json` が更新されると次の再試行で自動的に起動する
- ソケット既定値: `$XDG_RUNTIME_DIR/harmion/wiki.sock`
  （`XDG_RUNTIME_DIR` 未設定時は `/tmp/harmion-wiki-m0.sock`）。`WIKI_SOCKET` で明示上書きできる
- 実行例: `wiki-server serve --node "$HOME/.local/share/harmion/main"`

`harmion-update --systemd` でほかの unit と一緒に配置され、`harmion-update --restart` で
`harmion@main.service` と `harmion-wiki@main.service` を再起動する（再起動前に `reset-failed` も実行する）。
初回は所有者が有効化する。
管理 TUI の承認受信箱からも承認できる。同名の承認済み Provider がある場合は確認画面に
置き換えが明示され、`replace: true` と `expected_manifest_digests` で置換対象の現在 digest を固定して送られる。`wiki-server connect` は Ctrl-C や
タイムアウトで保留中の要求を取り下げ、接続が成立すると前のアプリの grant を失効させる。

```sh
# 初回、または refresh が失効したときの接続認可
wiki-server connect --node "$HOME/.local/share/harmion/main"
# 別 terminal で所有者が承認する。既存 Provider を置き換える再接続では --replace を付ける
# （CLI は現在の承認済み digest を取得する。固定する場合は --expected-manifest-digest NAME=DIGEST）。
harmion --node "$HOME/.local/share/harmion/main" connect list
harmion --node "$HOME/.local/share/harmion/main" connect approve CONNECTION_ID --replace

systemctl --user daemon-reload
systemctl --user enable --now harmion-wiki@main.service
systemctl --user status harmion-wiki@main.service
journalctl --user -u harmion-wiki@main.service -n 100 --no-pager
```

接続認可をやり直したあとは、Wiki サービスを手動で再起動しなくても次の再試行で起動する。
それでも `failed` が残る場合は `systemctl --user reset-failed harmion-wiki@main.service` を実行して
から `systemctl --user restart harmion-wiki@main.service` を実行する。

`connect approve` は所有者の R2 操作なので、署名できる所有者鍵（ssh-agent など）と端末確認が必要。
`credentials.json` はノードディレクトリに 0600 で保存され、access token は期限前に自動更新される。
`harmion-wiki@main.service` を有効にすると `Wants=` により `harmion@main.service` も起動対象になる。
ログアウト後に止めない場合は `loginctl enable-linger "$USER"` も必要。
`wiki-server status` は既定のソケットに接続し、接続中のノードディレクトリと Content 件数を確認できる。

## MCP server（harmion-mcp）

`harmion-mcp` は通常の Harmion App API クライアントとしてノードに接続し、
MCP Streamable HTTP のエンドポイントを提供する。権限境界とツール契約は
[MCP の設計](../apps/mcp/design.md)を参照する。

- unit template: [harmion-mcp@.service](../../deploy/systemd/harmion-mcp@.service)
- サービス名: `harmion-mcp@main.service`
- 起動順: `Wants=harmion@%i.service` / `After=harmion@%i.service`
- bind: 既定の `127.0.0.1:8787` のまま。unit は `--allow-unauthenticated` を付けず、
  Bearer トークン認証を必須にする
- トークン: unit は `EnvironmentFile=%h/.config/harmion/mcp-%i.env` を必須で読む。
  ファイルが無い場合は起動を失敗させる（自動生成したトークンを journal へ出さない）。
  ファイルは所有者限定の 0600 にし、`HARMION_MCP_TOKEN=<64 桁小文字 hex>` を書く
- 再起動: `Restart=on-failure`（5秒後、`StartLimitIntervalSec=0` で打ち切らない）。
  ノード起動前や `connect` の所有者承認前は失敗し続け、接続後は次の再試行で起動する

初回はノードが稼働していることを確認してから `harmion-mcp connect` でアプリ資格情報を取得する。
`connect` は統合接続フローで要求を出し、所有者が承認するまで待つ。
資格情報は `<state_dir>/mcp-credentials.json`（`--state-dir` 省略時は
`<node>/mcp-credentials.json`、0600）に保存され、`wiki-server` が使う
`<node>/credentials.json` とは別ファイルなので同じ `--node` ディレクトリでも干渉しない。

```sh
# 0600 の環境ファイルを作る。値は端末やシェル履歴へ表示しない。
umask 077
install -d -m 700 "$HOME/.config/harmion"
install -m 600 /dev/null "$HOME/.config/harmion/mcp-main.env"
printf 'HARMION_MCP_TOKEN=%s\n' \
  "$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')" \
  > "$HOME/.config/harmion/mcp-main.env"
grep -q '^HARMION_MCP_TOKEN=[0-9a-f]\{64\}$' "$HOME/.config/harmion/mcp-main.env"

# 初回、または資格情報の refresh が失効したときの接続認可
"$HOME/.local/bin/harmion-mcp" connect --node "$HOME/.local/share/harmion/main"
# 別 terminal で所有者が承認する
harmion --node "$HOME/.local/share/harmion/main" connect list
harmion --node "$HOME/.local/share/harmion/main" connect approve CONNECTION_ID

"$HOME/.local/bin/harmion-mcp" status --node "$HOME/.local/share/harmion/main"
systemctl --user daemon-reload
systemctl --user enable --now harmion-mcp@main.service
systemctl --user status harmion-mcp@main.service
journalctl --user -u harmion-mcp@main.service -n 100 --no-pager
```

`harmion-update --systemd` でほかの unit と一緒に配置され、`harmion-update --restart` で
`harmion@main.service` と導入済みの `harmion-wiki@main.service` を再起動する。
`harmion-mcp@` は `EnvironmentFile` が必須のため、未設定ホストでは起動・再起動せず、
現在稼働中（`is-active`）または有効化済み（`is-enabled`）のインスタンス
（`harmion-mcp@<instance>.service`、複数可）だけを `reset-failed` のあと再起動する。
初回は所有者が有効化する。`harmion-mcp@main.service` を有効にすると `Wants=` により
`harmion@main.service` も起動対象になる。
接続認可やトークンファイルを直したあと `failed` が残る場合は
`systemctl --user reset-failed harmion-mcp@main.service` のあとに再起動する。

MCP クライアントからは `http://127.0.0.1:8787/mcp` に接続し、`Authorization: Bearer <token>` を付ける。
トークンは上の 0600 ファイルから読み、クライアント設定やログへ平文で残さない。

```sh
token="$(sed -n 's/^HARMION_MCP_TOKEN=//p' "$HOME/.config/harmion/mcp-main.env")"
curl -sS http://127.0.0.1:8787/mcp \
  -H "Authorization: Bearer $token" \
  -H 'Content-Type: application/json' \
  -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"curl","version":"1"}}}'
```

## 暗号化したオフサイトバックアップ

同じディスクへのコピーはディスク障害で本体と同時に失われるため、バックアップは
別ホスト・別クラウドへ暗号化して置く。`harmiond snapshot` は SQLite の
`VACUUM INTO` を使い、daemon を止めずに一貫した DB snapshot を作る。DB 以外の
`node.json`・鍵・設定は snapshot の後にコピーするため、DB と同時点であることは
保証しない（鍵・設定の変更と重なった場合は世代がずれ得る）。

```sh
umask 077
install -d -m 700 "$HOME/.local/share/harmion-snapshots"
"$HOME/.local/bin/harmiond" snapshot "$HOME/.local/share/harmion/main" \
  "$HOME/.local/share/harmion-snapshots/main-$(date -u +%Y%m%dT%H%M%SZ)"
```

snapshot の出力先は**まだ存在しないディレクトリ**にする。`harmiond snapshot` は
既存ディレクトリへは書き込まない。

snapshot は**ノードの秘密鍵を含む**。平文のまま共有・クラウド公開しない。
このリポジトリの [harmion-backup.sh](../../deploy/backup/harmion-backup.sh) は
node directory を1引数で受け取り、snapshot を `tar` し、GPG の AES-256 で暗号化して
Cloudflare Workers KV へ送る。作業用の一時ディレクトリは `mktemp` で作り、終了時に
自分が作ったものだけを削除する。

1. 初回だけ、オフラインで保管する 32 バイト以上の passphrase ファイルを作る。
2. Workers KV namespace を1つ作り、その ID を環境ファイルへ書く。
3. `harmion-backup` と systemd user timer を導入し、1回手動実行して復号できることを確認する。

```sh
# passphrase は所有者だけが読める場所に作り、同じ内容をオフライン媒体へも保存する。
install -d -m 700 "$HOME/.config/harmion"
head -c 32 /dev/urandom | base64 > "$HOME/.config/harmion/backup.key"
chmod 600 "$HOME/.config/harmion/backup.key"

# wrangler は nix profile へ入れず、必要なときだけ nix shell で使う。
nix shell nixpkgs#wrangler -c wrangler login
nix shell nixpkgs#wrangler -c wrangler kv namespace create harmion-backups
# 表示された namespace id と account id を控える。

# 推奨: KV 書き込み専用の Cloudflare API token を作り、0600 のファイルへ保存する。
# Dashboard → My Profile → API Tokens → Create Custom Token
#   Permissions: Account / Workers KV Storage / Edit
#   Account Resources: 対象アカウント
# token の値は argv や shell 履歴へ出さない（エディタで直接書く）。
install -m 600 /dev/null "$HOME/.config/harmion/cloudflare-kv-token"
# 例: editor "$HOME/.config/harmion/cloudflare-kv-token"

cat > "$HOME/.config/harmion/backup.env" <<EOF
HARMION_BACKUP_KEY=$HOME/.config/harmion/backup.key
HARMION_BACKUP_KV=<namespace-id>
CLOUDFLARE_ACCOUNT_ID=<account-id>
HARMION_CF_TOKEN=$HOME/.config/harmion/cloudflare-kv-token
EOF
chmod 600 "$HOME/.config/harmion/backup.env"

install -m 700 deploy/backup/harmion-backup.sh "$HOME/.local/bin/harmion-backup"
install -m 600 deploy/systemd/harmion-backup@.service \
  deploy/systemd/harmion-backup@.timer "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
systemctl --user start harmion-backup@main.service
systemctl --user enable --now harmion-backup@main.timer
```

`HARMION_CF_TOKEN` の代わりに `HARMION_CF_OAUTH`（access/refresh token の JSON）も
使えるが、wrangler と同じ refresh token を共有すると OAuth のローテーション／再利用検知で
家族ごと失効する。OAuth 経路を使う場合は wrangler と設定を共有しない。
### 1Password CLI から KV token を読む

PC 起動中で 1Password が unlock されている間だけ読む場合は、KV token を 1Password の
API Credential item に保存し、`backup.env` に `op://` 参照を書く。`op` が使えないときは
`HARMION_CF_TOKEN` ファイルへフォールバックする。

- 1Password アプリ: Settings → Developer → **Integrate with 1Password CLI** を ON
- `op` を PATH に置く（このリポジトリの dev shell か nix profile）
- item の field を `op://Vault/Item/field` の形で指定する

```sh
cat >> "$HOME/.config/harmion/backup.env" <<'EOF'
HARMION_CF_TOKEN_OP_REF=op://Private/Cloudflare-KV/credential
EOF
chmod 600 "$HOME/.config/harmion/backup.env"
```
参照は item ID からも取得できる。下の出力は field の label と reference だけで、
secret の値は表示しない。

```sh
op item get xs5zpbkk5v3pgnu65rxmei7jfq --format json \
  | jq -r '.fields[] | select(.reference) | [.label, .reference] | @tsv'
```

デスクトップアプリの item で field のメニューから **Copy Secret Reference** を選んでもよい。
設定後、値は表示せずに成功だけ確認する。

```sh
op read "$HARMION_CF_TOKEN_OP_REF" >/dev/null && echo OK
```

日次の timer は画面ロック中に走ることがあり、`op` の**デスクトップアプリ連携は
systemd の oneshot からは使えない**（接続が reset するか、unlock 待ちで止まる）。
無人実行では、item だけを read できる service account を作り、その token を 0600
ファイルへ置いて `HARMION_OP_SERVICE_ACCOUNT_TOKEN=/path/to/token` を設定する。
service account token は、0600 の `backup.env` に **環境変数として直接**置いてもよい
（`op` がそのまま読む。unit へ `Environment=` で直書きすると `systemctl cat`/`show` に
出るため、`EnvironmentFile` に置く）。

```sh
config="$HOME/.config/harmion/backup.env"
mkdir -p "$(dirname "$config")"
[ -e "$config" ] || install -m 600 /dev/null "$config"
chmod 600 "$config"
cat >> "$config" <<'EOF'
OP_SERVICE_ACCOUNT_TOKEN=ops_...
EOF
```

ファイルパスを渡す `HARMION_OP_SERVICE_ACCOUNT_TOKEN=/path/to/token` でも同じように動く。
どちらも使えない場合は `HARMION_CF_TOKEN` ファイルが最後のフォールバックになる。

`HARMION_CF_TOKEN` の代わりに `HARMION_CF_OAUTH`（access/refresh token の JSON）も
使えるが、wrangler と同じ refresh token を共有すると OAuth のローテーション／再利用検知で
家族ごと失効する。OAuth 経路を使う場合は wrangler と設定を共有しない。
`harmion-backup@main.service` は snapshot を作るだけで daemon を停止しない。
timer は日次で動く。アップロード後、同じ node の古い世代を `HARMION_BACKUP_KEEP`
（既定 14、1以上）だけ残して削除する。暗号化後の archive が Workers KV の値上限
（25 MiB）を超える場合は、アップロードせず失敗する。`curl` には接続・全体の
timeout と再試行を設定し、unit にも `TimeoutStartSec` を設定している。
復元は **新しい Node ID** で行うため、次のように別 directory へ
展開して `restore` する。同じ Node ID のまま上書きしない。

```sh
umask 077
# 1. KV から最新の archive を取り出し、GPG で復号する。
#    オブジェクトの prefix は node directory 名（main なら main/）。
KEY="main/$(wrangler kv key list --namespace-id "$HARMION_BACKUP_KV" --remote \
  | jq -r '.[].name' | sort | tail -1)"
wrangler kv key get "$KEY" --namespace-id "$HARMION_BACKUP_KV" --remote \
  > "$HOME/.local/share/harmion-backup.tar.gpg"
gpg --batch --yes --decrypt --passphrase-file "$HOME/.config/harmion/backup.key" \
  --output "$HOME/.local/share/harmion-backup.tar" \
  "$HOME/.local/share/harmion-backup.tar.gpg"

# 2. 未作成の owner-only directory へ展開し、restore する
install -d -m 700 "$HOME/.local/share/harmion-restore"
tar -C "$HOME/.local/share/harmion-restore" -xf "$HOME/.local/share/harmion-backup.tar"
"$HOME/.local/bin/harmiond" restore "$HOME/.local/share/harmion-restore" \
  "$HOME/.local/share/harmion/restored"

# 3. 所有者の credential は復元されない。daemon を止めたまま再登録する。
#    R2 は owner-status が enforce=true のまま失敗する（fail closed）。
"$HOME/.local/bin/harmiond" owner-enroll "$HOME/.local/share/harmion/restored" \
  --ssh-key "$HOME/.ssh/id_ed25519.pub"

# 4. 別 terminal で復元先を起動し、identity・owner-status・sync-status を確認する
"$HOME/.local/bin/harmiond" run "$HOME/.local/share/harmion/restored" \
  --peer-transport https --sync-seconds 0
# 5. 確認後に平文 tar と展開コピーを削除する
rm -rf "$HOME/.local/share/harmion-restore" "$HOME/.local/share/harmion-backup.tar"
```

復元演習の合否には `node identity` だけでなく、`owner status` の `enforce=true` と
`audit_valid=true`、再登録した鍵での `owner enroll`/`peer join` 成功を含める。

復元演習は四半期に1回以上行い、復元先で `node identity`・`sync status` が読めることを確認する。
GPG passphrase を失うとバックアップは復号できない。passphrase とノード鍵を同じ場所へ
置かず、少なくとも1つはオフライン媒体へ保管する。

## Peer v2 の時計巻き戻しからの復旧

NTP の後方修正や VM snapshot の復元で壁時計が戻ると、署名 HTTPS Peer v2 は
`ClockReversal` で 503 を返し続ける。daemon を停止した状態で、所有者が次を実行する。
live challenge は破棄されるが、保存済みデータと membership は変更しない。

```sh
systemctl --user stop harmion@main.service
"$HOME/.local/bin/harmiond" reset-peer-v2 "$HOME/.local/share/harmion/main"
systemctl --user start harmion@main.service
```

## 廃止した OAuth CA と管理 UI

ブラウザ OAuth 用 loopback HTTPS/CA、`oauth-provision`/`oauth-root`、管理 Web アプリ (`harmion-admin`) と管理 UI 用 CA は削除した。ローカルアプリの接続認可は App API の HTTP over UDS と `harmion tui`/管理 CLI の所有者承認で行う。Android SDK アプリのデータプレーンだけは別UID制約のため暫定 pinned loopback HTTPS を維持する（詳細は [node-management.md](../core/node-management.md)）。

ホストに残る旧管理 Web の symlink・状態ディレクトリ・旧 CA root PEM、ノード内の旧 `oauth-identity.json`・
旧 `admin.secret` は `scripts/cleanup-legacy-admin.sh` で整理できる。既定は dry-run で、内容を確認してから
`--apply` を付ける。ノードの `node.json`・`connection.json`・`node.db` は変更しない。新 daemon も起動時に
ノード内の旧 `admin.secret` を削除し、旧 admin app 資格情報を失効させる。ブラウザや OS の信頼ストアへ
登録した旧 CA は手動で削除する。

```sh
scripts/cleanup-legacy-admin.sh
scripts/cleanup-legacy-admin.sh --apply
```

`$HOME/.local/share/harmion/*/node.json` を持つノードを自動で走査する。別の場所のノードは `--node DIR` を
指定する。`harmion-admin` が symlink でなく通常ファイルの場合は消さず警告だけ出す。

## 既存ノードを管理プレーンへ移行する

管理プレーンの再設計 (C-12〜C-17) は互換期間を設けない。旧バイナリと旧 App API/ブラウザ OAuth の
クライアントは新ノードでは動かないため、ノードと利用アプリを一斉に切り替える。

1. サービスを停止し、ノードディレクトリ全体を所有者限定のバックアップへコピーする
   （[更新・バックアップ・失敗時の対応](#更新バックアップ失敗時の対応)の停止・バックアップ手順に従う）。
2. 新バイナリをビルドしてインストールする。`harmion-update --from-local .` は git 追跡ファイルだけを
   ビルドするため、変更はコミットしてから使う。旧 `harmion-admin` は新しい profile に含まれない。
3. `scripts/cleanup-legacy-admin.sh` を dry-run で確認してから `--apply` を実行する。
   旧 `harmion-admin` symlink、`~/.local/share/harmion/admin-ui`、旧管理/OAuth の root PEM、
   ノード内の `oauth-identity.json` と旧 `admin.secret` を削除する。ブラウザ/OS の旧 CA 信頼は手動で外す。
4. サービスを起動する。新 daemon は起動時に次を自動で処理する。
   - `node.json` の旧 `app_listen` / `oauth_listen` を無視し、次回書き込みで消す
   - `connection.json` を旧 `version:1` endpoint から `version:2` の UDS `socket` へ書き換える
   - SQLite は schema v25 のまま。所有者 credential・`enforce`・監査・Content・通常アプリ行・
     既存 OAuth 行を保持する。旧 `oauth_pending` テーブルは未使用のまま残ってよい
   - 旧 `admin.secret` ファイルを削除し、旧 admin app 行（`manage_apps`/`manage_nodes` を持つ行）を
     失効・grant 初期化し、その OAuth family/code と Interpreter 登録を整合させる。旧 `admin.secret` の
     App API 資格情報は 401 になり、admin app 行は再起動しても復活しない
   - `admin.secret` が symlink・ハードリンク・通常ファイル以外・0600 でない場合は削除せず起動を拒否する
     （fail-closed）。手順 3 の cleanup スクリプトで停止中に除去するか、ファイル種別と権限を確認して手動で直す
   - 既存の所有者 credential があれば offline の再登録は不要。管理と CLI/TUI/Android の Content 操作は
     `harmion tui` / 管理 CLI / Android の in-process 管理プレーンの所有者操作へ切り替わる
5. 次で移行を確認する。

   ```sh
   systemctl --user is-active harmion@main.service
   harmion --node "$HOME/.local/share/harmion/main" owner status
   harmion --node "$HOME/.local/share/harmion/main" node capabilities
   harmion --node "$HOME/.local/share/harmion/main" tui
   ```

   `owner status` が `enforce` と所有者 credential を保持し、`node capabilities` に `merge-plan`/`export` と
   `management_subscriptions`/`management_progress`/`management_cancel` が出て、TUI で既存の Content と
   アプリを閲覧できればよい。ノードディレクトリに `admin.secret` がなく、旧 admin app が失効している
   ことも確認する。UDS は runtime dir の 0700 ディレクトリに 0600 で作られる。
6. ローカルアプリを新バイナリへ更新し、新しい UDS 接続フロー
   (`connect-start` → 所有者承認 → `connect-complete` → `POST /app/v1/oauth-token`) で再接続する。
   旧ブラウザ OAuth・旧 `connection.json` を使うアプリはそのままでは動かない。Android も新 APK を
   インストールし、SDK アプリは新接続フロー対応ビルドで承認し直す。`harmion` CLI のアプリ固有
   Interpreter 操作は `--app-token-file` で通常の access token を渡す（`admin.secret` の暗黙資格情報はない）。
7. 旧バイナリでの起動は保証しない。切り戻す場合は新 daemon を停止し、手順 1 のバックアップを使って
   所有者が復旧方針を決める。データだけを別ノードへ戻す場合は `harmiond restore` を使う
   （新しい Node ID と再承認が必要）。

再現可能な移行チェックは `cargo build -p harmiond -p harmion` の後に
`python3 design_checks/migration_process.py` で実行できる。旧レイアウトのノードと旧 `admin.secret`・
admin app を作り、Content・所有者・通常アプリ/OAuth 行を保持しつつ、旧 admin 資格情報が削除・失効し
新管理プレーンへ移行することを確認する。

## 更新・バックアップ・失敗時の対応

1. 新しい release をビルドし、検証結果を確認する。旧バイナリも別の場所に保管する。
2. 所有者がサービスを停止する。TUI/CLI などの操作も止め、daemon が終了したことを確認する。
3. **停止済みのノード directory 全体**を新しい所有者限定のバックアップ先へコピーする。
   DB だけでなく sidecar・鍵・設定・ローカル状態を含める。稼働中の単純ファイルコピーは
   coherent backup と扱わない。秘密を含むため共有・クラウド公開しない。
4. 停止中に実行ファイルを置き換え、必要なら unit を更新する。unit 変更時だけ
   `systemctl --user daemon-reload` を実行し、サービスを起動してログと状態を確認する。

```sh
systemctl --user stop harmion@main.service
systemctl --user is-active harmion@main.service  # inactive を確認（終了コード非0は想定）
# daemon 終了と他の同一ノードプロセスがないことを確認してからコピーする。
umask 077
install -d -m 700 "$HOME/.local/share/harmion-backups"
# 宛先は未作成の名前にする。既存バックアップへ混ぜない。
cp -a "$HOME/.local/share/harmion/main" \
  "$HOME/.local/share/harmion-backups/main-before-upgrade-UNIQUE"
# バックアップの所有者・mode とコピー完了を確認してから更新する。
install -m 700 target/release/harmiond "$HOME/.local/bin/harmiond"
install -m 700 target/release/harmion "$HOME/.local/bin/harmion"
systemctl --user start harmion@main.service
```

起動時に schema migration が行われることがある。**バイナリだけ旧版へ戻してよいとは限らない**。
旧版が新しい schema を扱えるかを確認し、失敗中に繰り返し書き換えない。
古いバックアップを元の場所へ戻し、同じ Node ID のまま再開する方法を rollback として使わない。
相手の受領済み cursor と食い違って更新が届かなくなる可能性がある。
バックアップから復元する場合は対応するバイナリで `harmiond restore BACKUP_DIR NEW_DIR` を使い、
**新しい Node ID・鍵・ログ世代で**復元した後、有効なノードから再承認を受けて `peer join` / `sync` する。
詳細と有効なノードがない場合の制限は[復元契約](native-quickstart.md#古いノードバックアップからの復元)を参照。
復元先は新しい instance を使うか、unit の絶対パスを明示的に変更する。古いノードを同時に起動しない。
Export は可読なデータ搬出であり、この秘密情報を含む運用バックアップと同じではない。

## 既知の上限

- membership log は 16,384 証明書で上限化している。到達すると新しい admission・退役・回復承認が
  `InvalidRequest` で失敗する。承認する peer は自分が管理する端末だけに限り、通常運用で
  この上限に近づけない。上限到達時はノードの復元（新しい Node ID）以外に圧縮手段がない。
- request receipt は合計 64 MiB を超えると古いものから前倒し回収する。同一 request_id の
  再送が元の結果を返せる保証は、receipt が残っている間だけである。高頻度・大容量の保存を
  常時行う用途には向かない。
- snapshot は同一 Node ID・鍵を含むため、`harmiond run <snapshot>` は拒否される。
  snapshot からの復帰は必ず `restore` で新しい Node ID を作る。

## この artifact の検証範囲

```sh
nix develop --command python3 design_checks/linux_service.py
```

検証は unit の固定設定と危険な自動操作の不在を検査する。`systemd-analyze` が利用できる場合は、
一時 directory に実行ファイルの代役を置き、検証用に `ExecStart` のみ差し替えて構文を確認する。
実際のユーザーサービスの登録・起動・停止、ホストへのインストールは行わない。
この静的検証だけで systemd 配下の実ライフサイクル、ログアウト、実kernel suspend、
実ネットワーク切替、リレーの本番可用性を検証済みとはしない。daemon 自体の再起動・同期の
プロセス検証は[native の検証手順](native-quickstart.md#検証)を別途参照する。
