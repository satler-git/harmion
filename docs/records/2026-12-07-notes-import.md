# Scrapbox と Obsidian の一回限りの取込

状態: 記録
対象: Folio の Wiki データ（native `main` ノード）
最終更新: 2026-12-07
正となる実装: [apps/notes-import](../../apps/notes-import)

既存の Scrapbox 2プロジェクトと Obsidian 2 vault を、native の `main` ノードへ取り込んだ。取込は繰り返し使うAPIではなく、[`notes-import`](../../apps/notes-import/README.md) という独立した一回限りのCLIとして実装した。

## 1. 着手前に確認した既存実装

- [`harmiond import-note`](../../apps/daemon/src/import_note.rs) は1ノートずつ、停止ノードへ画像付きで取り込める。決定論的IDと再試行は既にあった。ただし frontmatter・定期ノート・リンク解決・一括処理はない。
- [`wiki-server import`](../../apps/wiki-server/src/import.rs) は自前の `--raw` export 形式だけを読む。node バックエンドでは501で、Obsidian/Scrapboxの変換もしない。
- したがって、変換と一括書き込みを新しく作り、ノードへの書き込みは既存の管理者経路（停止ノード、admin secret、`application::save`）を再利用した。

## 2. 決めたこと

- 実装は [apps/notes-import](../../apps/notes-import) の独立CLI。workspace member とし、flake に `notes-import` パッケージを追加した。
- 書き込み先は停止した `main` ノード。Content ID は `SHA-256("harmion/vault-import/v1\0" + source + "\0" + 相対パス or ページID)`。
- 既存Contentは上書きしない。同じIDが内容違いで存在した場合だけ失敗としてレポートする。
- 重複タイトル・雛形・不要ページは取込時に選別しない（D-13）。整理は W-2 で行う。
- Obsidian は vault 内で完結してリンクを解決する。vault 間のタイトルリンクはID化しない。
- Scrapbox は複数プロジェクトを同時に読み、プロジェクトを別名前空間として `(project, title)` で解決する。`/satler/...` と `/satler-p/...` は対応するプロジェクトのIDへ、外部プロジェクトは `https://scrapbox.io/...` へ変換する。
- 一意に解決できるリンクは `[[id:<hex>|表示名]]` に正規化する。見出し付きは `[[id:<hex>#section|表示名]]`、同一ページの `[[#section]]` は現在ページのIDにする。曖昧・未解決・ブロック参照は元のタイトルのまま残す。
- 画像は本文の埋め込みと `localCover` だけを添付Contentにする。未参照画像は取り込まない。
- frontmatter は本文から除き、`aliases` → `wiki.aliases`、`tags` → `wiki.tags`、それ以外 → `user.*` にする（空白は `-`）。
- 定期ノートはパスから判定し、`wiki.period` / `wiki.date` を付ける。週次・月次はタイトルを `YYYY-Www` / `YYYY-MM` に正規化し、元のファイル名を alias に残す。

変換の詳細と使い方は [README](../../apps/notes-import/README.md) にある。

## 3. 実行結果

`main` ノードを停止し、`~/.local/share/harmion/backups/notes-import-2026-12-06` にスナップショットを取ってから実行した。

| ソース | ページ | 画像 | 失敗 |
|---|---:|---:|---:|
| `zk`（Obsidian） | 715 | 46 | 0 |
| `neozk`（Obsidian） | 222 | 60 | 0 |
| `satler` + `satler-p`（Scrapbox） | 93 | 0 | 0 |
| 合計 | **1030** | **106** | **0** |

`zk` の725件のうち10件は `tpl/` 配下のため除外した。画像106件は102個の原本に畳まれた（同一バイト列が4件）。

実行後の `main` ノード:

- `search_contents` 1261（取込前125 + 1030ページ + 106添付）
- `kind=wiki` 1140、`kind=attachment` 106
- `attachment_originals` 102件・約38MB
- `wiki.period`: daily 312、weekly 13、monthly 4、yearly 2
- ソース間の重複タイトル24組（`satler` 4、`Rust` 3 など）。D-13 のとおり統合していない。

同ソースの再実行は、`zk` で715ページ・46画像がすべてskipされ、`accepted_high` も増えなかった。部分失敗時の再実行も同じIDで再利用できる。

## 4. 確認

- `cargo test -p harmion-notes-import` は14件通過。frontmatter、定期ノート、Obsidian/Scrapboxの変換、リンク正規化、同一ページ見出し、ノード書き込み、dry-run、再実行のskipを含む。
- `cargo clippy -p harmion-notes-import --all-targets -- -D warnings` は警告なし。
- `main` のスナップショットを復元した別ノードで、3ソースを順に取り込むリハーサルを先に実施した。
- 実取り込み後、`harmion@main.service` を再起動し、`active` と `ready` を確認した。

## 5. 残っていること

- `zk` 20件、`neozk` 92件、`satler` 17件、`satler-p` 86件のリンクが未解決。存在しないページ、別vaultのページ、PDF/音声、テンプレートなどが主。レポートに残した。
- Scrapboxの外部プロジェクトへのリンク、Obsidianの `#tag` は本文のまま。前者はURL、後者はテキストとして残る。
- 画像付きの非画像添付（PDF・MP3・WAV）は取り込まず、参照を残した。
- 重複タイトルと未解決リンクの整理は W-2。`wiki-server import` の node 対応（W-1a）は今回の一回限り用途とは別に残る。
- Folio 側で一覧・検索・リンク・画像表示を実使用で確認する（G1）。
