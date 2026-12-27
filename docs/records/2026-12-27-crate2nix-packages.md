# native package を crate2nix に移行した（2026-12-27）

crane のパッケージ単位ビルドは、パッケージの依存 closure をまとめて Cargo に渡すため、
workspace 全体で作った `cargoArtifacts` と feature 解決が一致せず、共有クレートを変更したときも
`serde` / `tokio` / `rustls` などの外部クレートを各パッケージで再コンパイルしていた。
crate2nix で workspace の各クレートを個別の Nix derivation にし、外部クレートも feature セット単位で
共有・再利用できるようにした。

## 変更

- [flake.nix](../../flake.nix) の crane input を crate2nix input に置き換え、`mkHarmion` を
  crate2nix の `workspaceMembers.<crate>.build` の薄いラッパーにした。バイナリのほか、
  これまでどおり desktop file・アイコン・systemd unit・ライセンス・`wrapProgram` を配置する。
- ビルドには fenix stable の rustc/cargo と crate2nix の `buildRustCrate` を使い、
  `defaultTargetCfgFromRustc = true` で build script が target の atomic/feature cfg を受け取れるようにした
  （`wgpu-hal` が `supports_64bit_atomics` を build script で判定するため）。
- [Cargo.nix](../../Cargo.nix) と [crate-hashes.json](../../crate-hashes.json) を
  crate2nix 0.17.0-alpha.1 で生成して追跡する。生成コマンドは
  `nix develop --command crate2nix generate --no-embed-lib --no-crate2nix-lib-default`。
  devShell に crate2nix を追加した。`Cargo.toml` / `Cargo.lock` を変えたら再生成する。
- [crate2nix-config.nix](../../crate2nix-config.nix) に `baseConfig = "0.16"`
  （workspace の feature unification、Cargo の profile / lint / `.cargo/config.toml` の適用）と
  次のクレート設定を置いた。
  - `harmion` と `harmion-wiki-gui` はクレート外の `licenses/...` を `include_str!` するため、
    `lib.fileset` でクレートとライセンスを含めた `src` と `workspaceMember` を指定。
  - `harmion-wiki-gui` の `WIKI_SANS_FONT` / `WIKI_SANS_SEMIBOLD_FONT` / `WIKI_MONO_FONT`。
  - `wayland-sys` と `yeslogic-fontconfig-sys` の pkg-config 依存、`xkbcommon` と GUI バイナリの
    最終リンク用 `libxkbcommon` / `libxcb`。
  - `libsqlite3-sys` は nixpkgs の default override がシステム SQLite を使うため、
    bundled SQLite を使うよう `LIBSQLITE3_SYS_USE_PKG_CONFIG = "0"` を上書き。

## 検証

- `nix build .#packages.x86_64-linux.default --no-link` が成功（全9パッケージ）。
- 続けて `nix build .#packages.x86_64-linux.default --no-link --dry-run` は再ビルドなし。
- 各パッケージの `bin` と `share/{applications,icons,systemd,licenses,harmion}` を確認。
- 一時コピーでの実測では、`wiki-server` のソース変更は crate2nix で1クレート・17.1秒
  （crane 42.4秒）、`crates/wiki-core` 変更は crate2nix で3クレート・25.3秒
  （crane 2パッケージ・54.3秒）だった。crate2nix は外部クレートを再コンパイルしなかった。
