# native package を crane 化してソースをパッケージ単位に絞った（2026-12-27）

`mkHarmion` が全パッケージで `src = self`（リポジトリ全体）を使っていたため、追跡ファイルを
1つ変えるだけで全パッケージのソースハッシュが変わり、`harmion-update` のたびに全パッケージが
作り直されていた。crane を導入し、依存成果物とソースの両方をパッケージ単位で共有・分離した。

## 変更

- [flake.nix](../../flake.nix) に crane input を追加し、`mkHarmion` を `craneLib.buildPackage` で実装した。
- 全パッケージ共通の `cargoArtifacts = craneLib.buildDepsOnly` を1回だけ作り、各パッケージは再利用する。
- 各パッケージの `src` は、その crate の workspace 依存 closure・root の `Cargo.toml` / `Cargo.lock`・
  `[patch]` の `third_party`・必要なライセンスだけを実体として含め、他の workspace メンバーは
  `mkDummySrc` のスタブとして残す。これで Cargo の workspace 解決と `--locked` を保ちつつ、
  無関係なメンバーの `.rs` 変更では source の store path が変わらない。
- workspace の `members` を `crates/*` / `apps/*` の glob にし、クレートでない `apps/wiki` を
  `exclude` に置いた。
- crane の vendoring は crates.io の各 crate を symlink するため、`..` を跨ぐパス計算
  （`uniffi_bindgen` の `askama.toml`）が壊れる。vendor tree を実体コピーに展開して `config.toml` の
  パスも展開先へ書き換えた。
- `harmion-wiki@.service` は認可失効中やノード起動待ちで開始に失敗し続ける間も再試行するよう
  `StartLimitIntervalSec=0` にした。`harmion-update --restart` は再起動前に `reset-failed` を実行する。

## 検証

- `nix build .#packages.x86_64-linux.default --no-link` が成功（全9パッケージ）。
- `apps/cli/src/main.rs` に一時変更を入れると `wiki-server.src` は不変、`harmion.src` だけが変化した。
- `nix build .#packages.x86_64-linux.default --no-link --dry-run` は再ビルドなし。
- `cargo nextest run -p harmion-wiki-server -p harmion --locked --no-fail-fast`（196 passed）、
  `cargo metadata --locked`、`nix fmt -- --check flake.nix`、`perl scripts/check-doc-links.pl`、
  `bash -n scripts/harmion-update` が成功。
