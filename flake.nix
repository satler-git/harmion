{
  description = "Harmion — local-first personal data cluster (native node, daemon, CLI)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      fenix,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      eachSystem = nixpkgs.lib.genAttrs systems;
    in
    {
      devShells = eachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          fenixPkgs = fenix.packages.${system};
          rust = fenixPkgs.combine [
            (fenixPkgs.stable.withComponents [
              "cargo"
              "rustc"
              "rustfmt"
              "clippy"
              "rust-src"
            ])
            # `cargo check -p harmion-domain -p harmion-protocol -p harmion-node
            # --target wasm32-unknown-unknown` needs this target's std.
            fenixPkgs.targets.wasm32-unknown-unknown.stable.rust-std
          ];
          # rustc_codegen_cranelift（cg_clif）は nightly 専用の codegen backend。
          # 既定 shell に混ぜると stable の rustc を隠してしまうので、
          # `nix develop .#cranelift` からのみ使う。
          craneliftRust = fenixPkgs.combine [
            (fenixPkgs.latest.withComponents [
              "cargo"
              "rustc"
            ])
            fenixPkgs.latest.rustc-codegen-cranelift
          ];
          # Androidノードのビルド用。SDK/NDKのライセンスはNix式で明示的に受理する。
          # `nix develop .#android` からのみ評価される（既定シェルには含めない）。
          androidPkgs = import nixpkgs {
            inherit system;
            config.allowUnfree = true;
          };
          androidSdk = (androidPkgs.androidenv.override { licenseAccepted = true; }).composeAndroidPackages {
            platformVersions = [ "37.2" ];
            buildToolsVersions = [ "37.0.0" ];
            includeNDK = true;
            ndkVersions = [ "30.0.16248370" ];
            includeSources = false;
            includeEmulator = true;
            includeSystemImages = true;
            systemImageTypes = [ "google_apis" ];
            abiVersions = [ "x86_64" ];
            cmdLineToolsVersion = "latest";
          };
          androidRust = fenixPkgs.combine [
            (fenixPkgs.stable.withComponents [
              "cargo"
              "rustc"
              "rustfmt"
              "clippy"
              "rust-src"
            ])
            fenixPkgs.targets.aarch64-linux-android.stable.rust-std
            fenixPkgs.targets.armv7-linux-androideabi.stable.rust-std
            fenixPkgs.targets.x86_64-linux-android.stable.rust-std
          ];
          # 既定 shell のツール群。cranelift shell も同じものを使う。
          devPackages = [
            rust
            # ring / libsqlite3-sys ("bundled") need a C toolchain in build scripts.
            pkgs.stdenv.cc
            # deploy/cloudflare/build.sh post-processes the wasm bridge.
            pkgs.wasm-bindgen-cli
            # ring's wasm C sources need an unwrapped clang; the wrapped
            # compiler injects x86 hardening flags that wasm rejects.
            pkgs.llvmPackages.clang-unwrapped
            # Cloudflare Worker tooling (wrangler) and node --check.
            pkgs.nodejs
            # Cloudflare Workers/DO の OAuth ログインと deploy。
            pkgs.wrangler
            # design_checks/*.py
            pkgs.python3
            # scripts/check-doc-links.pl
            pkgs.perl
            # scripts/generate-third-party-notices.sh
            pkgs.cargo-about
            # CI の依存脆弱性チェック用。
            pkgs.cargo-audit
            # Inspecting node DBs during operation/recovery.
            pkgs.sqlite
            # AntiWebUI (Wiki M0): pkg-config metadata, fonts and Wayland.
            pkgs.pkg-config
            pkgs.fontconfig
            pkgs.freetype
            pkgs.noto-fonts-cjk-sans
            pkgs.jetbrains-mono
            # Folio Desktop (D-59): IBM Plex Sans JP for body/UI, Monaspace Argon for code.
            pkgs.ibm-plex.sans-jp
            pkgs.monaspace
            pkgs.wayland
            pkgs.libxkbcommon
            pkgs.vulkan-loader
            pkgs.mesa
            pkgs.libglvnd
            # X11 backend (Xvfb screenshots) and the XCB libraries it links.
            pkgs.libxcb
            pkgs.xcbutil
            pkgs.xcbutilcursor
            pkgs.xcbutilimage
            pkgs.xcbutilkeysyms
            pkgs.xcbutilrenderutil
            pkgs.xcbutilwm
            pkgs.xcbutilxrm
            pkgs.libx11
            pkgs.xkeyboardconfig
          ];
          devShellHook = label: ''
            echo "${label}: $(rustc --version), node $(node --version), $(python3 --version)"
            # The cc-wrapper supplies the crt search paths. A user-level cargo
            # config that sets linker = "clang" cannot link build scripts here.
            export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="cc"
            export HARMION_WASM_CC="${pkgs.llvmPackages.clang-unwrapped}/bin/clang"
            # wgpu and AntiWebUI load Vulkan/EGL and Wayland at runtime.
            # NixOS puts the drivers in /run/opengl-driver, outside the
            # default loader search path of a dev shell.
            export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.wayland pkgs.vulkan-loader pkgs.libglvnd pkgs.mesa ]}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
            export XDG_DATA_DIRS="/run/opengl-driver/share''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
            if [ -f /run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json ]; then
              export __EGL_VENDOR_LIBRARY_FILENAMES="/run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json''${__EGL_VENDOR_LIBRARY_FILENAMES:+:$__EGL_VENDOR_LIBRARY_FILENAMES}"
            fi
            export WIKI_SANS_FONT="${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-Regular.otf"
            export WIKI_SANS_SEMIBOLD_FONT="${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-SemiBold.otf"
            export WIKI_MONO_FONT="${pkgs.monaspace}/share/fonts/opentype/MonaspaceArgon-Regular.otf"
          '';
        in
        {
          default = pkgs.mkShell {
            packages = devPackages ++ [
              # Rust のテストは `cargo test` ではなく `cargo nextest run` を使う。
              pkgs.cargo-nextest
            ];
            shellHook = devShellHook "harmion dev shell";
          };
          # cg_clif でビルドとテストを回すための shell。既定 shell と違い、
          # 成果物は target/cranelift に置いて stable の target/ と混ぜない。
          cranelift = pkgs.mkShell {
            packages = builtins.filter (p: p != rust) devPackages ++ [
              craneliftRust
              pkgs.cargo-nextest
            ];
            shellHook = devShellHook "harmion cranelift shell" + ''
              export RUSTFLAGS="-Zcodegen-backend=cranelift''${RUSTFLAGS:+ $RUSTFLAGS}"
              export CARGO_TARGET_DIR="''${CARGO_TARGET_DIR:-target/cranelift}"
            '';
          };
          android = androidPkgs.mkShell {
            packages = [
              androidRust
              # ring / libsqlite3-sys / NDK linkers need a C toolchain.
              androidPkgs.stdenv.cc
              androidPkgs.jdk
              androidPkgs.gradle_9
              androidSdk.androidsdk
              androidPkgs.android-tools
              androidPkgs.pkg-config
              androidPkgs.sqlite
              androidPkgs.nodejs
              androidPkgs.python3
              # Signing material is fetched from 1Password during release.
              androidPkgs._1password-cli
              androidPkgs.jq
            ];
            shellHook = ''
              export ANDROID_HOME="${androidSdk.androidsdk}/libexec/android-sdk"
              export ANDROID_SDK_ROOT="$ANDROID_HOME"
              export ANDROID_NDK_ROOT="$ANDROID_HOME/ndk/30.0.16248370"
              export JAVA_HOME="${androidPkgs.jdk}"
              # Host-side build scripts link with the cc-wrapper for the same
              # reason as in the default shell.
              export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="cc"
              echo "harmion android shell: $(rustc --version), Java $(${androidPkgs.jdk}/bin/java -version 2>&1 | head -1), SDK $ANDROID_HOME"
            '';
          };
        }
      );

      packages = eachSystem (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          lib = pkgs.lib;
          workspaceVersion =
            (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
          fenixPkgs = fenix.packages.${system};
          rust = fenixPkgs.combine [
            (fenixPkgs.stable.withComponents [
              "cargo"
              "rustc"
            ])
          ];
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rust;
            rustc = rust;
          };

          hudFonts = pkgs.symlinkJoin {
            name = "mote-hud-fonts";
            paths = [
              pkgs.ibm-plex
              pkgs.jetbrains-mono
              pkgs.noto-fonts-cjk-sans
            ];
          };

          mkHarmion =
            {
              pname,
              package,
              bins,
              extraInstall ? "",
              extraAttrs ? { },
            }:
            rustPlatform.buildRustPackage (
              {
                inherit pname;
                version = workspaceVersion;
                src = self;
                cargoLock = {
                  lockFile = ./Cargo.lock;
                  # The workspace lockfile contains git dependencies; one hash
                  # per git revision is enough. Crates patched to local paths
                  # in Cargo.toml are not git dependencies and must not be listed.
                  outputHashes = {
                    "anti-webui-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-internal-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-macros-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-style-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-symbols-outlined-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-wayland-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-wgpu-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-widgets-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "anti-webui-x11-0.1.0" = "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
                    "tree-sitter-ledger-0.0.1" = "sha256-+BgSLNGbtRsQZkw4gBe2K2pcGynDDv8bh9upN3lDPAg=";
                  };
                };
                cargoBuildFlags = [ "--package" package ];
                doCheck = false;
                nativeBuildInputs = [ pkgs.pkg-config ];
                buildInputs = [ pkgs.sqlite ];
                installPhase = ''
                  runHook preInstall
                  mkdir -p $out/bin
                  ${lib.concatMapStrings (bin: ''
                    binpath="$(find target -type f -path "*/release/${bin}" -print -quit)"
                    [ -n "$binpath" ] || { echo "missing target binary: ${bin}" >&2; exit 1; }
                    install -m755 "$binpath" $out/bin/${bin}
                  '') bins}
                  ${extraInstall}
                  runHook postInstall
                '';
              }
              // extraAttrs
            );

          harmiond = mkHarmion {
            pname = "harmiond";
            package = "harmiond";
            bins = [ "harmiond" ];
            extraInstall = ''
              install -Dm644 ${./deploy/systemd}/harmion@.service $out/share/systemd/user/harmion@.service
              install -Dm644 ${./deploy/systemd}/harmion-backup@.service $out/share/systemd/user/harmion-backup@.service
              install -Dm644 ${./deploy/systemd}/harmion-backup@.timer $out/share/systemd/user/harmion-backup@.timer
              install -Dm755 ${./deploy/backup/harmion-backup.sh} $out/share/harmion/harmion-backup.sh
              install -Dm644 ${./licenses/harmiond/THIRD-PARTY-NOTICES.txt} $out/share/licenses/harmiond/THIRD-PARTY-NOTICES.txt
            '';
          };

          notes-import = mkHarmion {
            pname = "notes-import";
            package = "harmion-notes-import";
            bins = [ "notes-import" ];
            extraInstall = ''
              install -Dm644 ${./licenses/notes-import/THIRD-PARTY-NOTICES.txt} $out/share/licenses/notes-import/THIRD-PARTY-NOTICES.txt
            '';
          };

          harmion = mkHarmion {
            pname = "harmion";
            package = "harmion";
            bins = [ "harmion" ];
            extraInstall = ''
              install -Dm644 ${./licenses/harmion/THIRD-PARTY-NOTICES.txt} $out/share/licenses/harmion/THIRD-PARTY-NOTICES.txt
            '';
          };

          mote = mkHarmion {
            pname = "mote";
            package = "mote";
            bins = [ "mote" ];
            extraInstall = ''
              install -Dm644 ${./licenses/mote/THIRD-PARTY-NOTICES.txt} $out/share/licenses/mote/THIRD-PARTY-NOTICES.txt
            '';
          };

          mote-hud = mkHarmion {
            pname = "mote-hud";
            package = "mote-hud";
            bins = [ "mote-hud" ];
            extraAttrs = {
              nativeBuildInputs = [
                pkgs.pkg-config
                pkgs.makeWrapper
              ];
              buildInputs = [
                pkgs.sqlite
                pkgs.fontconfig
                pkgs.freetype
                pkgs.wayland
                pkgs.libxkbcommon
                pkgs.vulkan-loader
                pkgs.mesa
                pkgs.libglvnd
                pkgs.libxcb
                pkgs.xcbutil
                pkgs.xcbutilcursor
                pkgs.xcbutilimage
                pkgs.xcbutilkeysyms
                pkgs.xcbutilrenderutil
                pkgs.xcbutilwm
                pkgs.xcbutilxrm
                pkgs.libx11
                pkgs.xkeyboardconfig
              ];
            };
            extraInstall = ''
              wrapProgram $out/bin/mote-hud \
                --prefix PATH : ${pkgs.lib.makeBinPath [ pkgs.wl-clipboard pkgs.imagemagick ]} \
                --prefix LD_LIBRARY_PATH : ${
                  pkgs.lib.makeLibraryPath [
                    pkgs.wayland
                    pkgs.vulkan-loader
                    pkgs.libglvnd
                    pkgs.mesa
                  ]
                } \
                --suffix XDG_DATA_DIRS : ${hudFonts}/share
              install -Dm644 ${./deploy/desktop}/mote-hud.desktop $out/share/applications/mote-hud.desktop
              substituteInPlace $out/share/applications/mote-hud.desktop \
                --replace-fail 'Exec=mote-hud toggle' "Exec=$out/bin/mote-hud toggle"
              install -Dm644 ${./apps/mote-hud/assets}/mote-hud.svg \
                $out/share/icons/hicolor/scalable/apps/mote-hud.svg
              install -Dm644 ${./licenses/mote-hud/THIRD-PARTY-NOTICES.txt} $out/share/licenses/mote-hud/THIRD-PARTY-NOTICES.txt
            '';
          };

          folio-desktop = mkHarmion {
            pname = "folio-desktop";
            package = "harmion-wiki-gui";
            bins = [ "wiki-gui" ];
            extraAttrs = {
              WIKI_SANS_FONT = "${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-Regular.otf";
              WIKI_SANS_SEMIBOLD_FONT = "${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-SemiBold.otf";
              WIKI_MONO_FONT = "${pkgs.monaspace}/share/fonts/opentype/MonaspaceArgon-Regular.otf";
              nativeBuildInputs = [
                pkgs.pkg-config
                pkgs.makeWrapper
              ];
              buildInputs = [
                pkgs.sqlite
                pkgs.fontconfig
                pkgs.freetype
                pkgs.wayland
                pkgs.libxkbcommon
                pkgs.vulkan-loader
                pkgs.mesa
                pkgs.libglvnd
                pkgs.libxcb
                pkgs.xcbutil
                pkgs.xcbutilcursor
                pkgs.xcbutilimage
                pkgs.xcbutilkeysyms
                pkgs.xcbutilrenderutil
                pkgs.xcbutilwm
                pkgs.xcbutilxrm
                pkgs.libx11
                pkgs.xkeyboardconfig
              ];
            };
            extraInstall = ''
              wrapProgram $out/bin/wiki-gui \
                --prefix LD_LIBRARY_PATH : ${
                  pkgs.lib.makeLibraryPath [
                    pkgs.wayland
                    pkgs.vulkan-loader
                    pkgs.libglvnd
                    pkgs.mesa
                  ]
                }
              ln -s wiki-gui $out/bin/folio-desktop
              install -Dm644 ${./deploy/desktop}/folio-desktop.desktop $out/share/applications/folio-desktop.desktop
              substituteInPlace $out/share/applications/folio-desktop.desktop \
                --replace-fail 'Exec=folio-desktop' "Exec=$out/bin/folio-desktop"
              install -Dm644 ${./apps/wiki-gui/assets}/folio-desktop.svg \
                $out/share/icons/hicolor/scalable/apps/folio-desktop.svg
              install -Dm644 ${./licenses/wiki-gui/THIRD-PARTY-NOTICES.txt} $out/share/licenses/folio-desktop/THIRD-PARTY-NOTICES.txt
            '';
          };

          wiki-server = mkHarmion {
            pname = "wiki-server";
            package = "harmion-wiki-server";
            bins = [ "wiki-server" ];
            extraInstall = ''
              install -Dm644 ${./deploy/systemd}/harmion-wiki@.service $out/share/systemd/user/harmion-wiki@.service
              install -Dm644 ${./licenses/wiki-server}/THIRD-PARTY-NOTICES.txt $out/share/licenses/wiki-server/THIRD-PARTY-NOTICES.txt
            '';
          };

          wiki-lsp = mkHarmion {
            pname = "wiki-lsp";
            package = "harmion-wiki-lsp";
            bins = [ "wiki-lsp" ];
            extraInstall = ''
              install -Dm644 ${./licenses/wiki-lsp}/THIRD-PARTY-NOTICES.txt $out/share/licenses/wiki-lsp/THIRD-PARTY-NOTICES.txt
            '';
          };

          harmion-update = pkgs.writeShellScriptBin "harmion-update" (
            builtins.readFile ./scripts/harmion-update
          );
        in
        {
          inherit
            harmion
            harmion-update
            harmiond
            mote
            mote-hud
            notes-import
            folio-desktop
            wiki-server
            wiki-lsp
            ;

          default = pkgs.buildEnv {
            name = "harmion";
            paths = [
              harmiond
              harmion
              mote
              mote-hud
              harmion-update
              notes-import
              folio-desktop
              wiki-server
              wiki-lsp
            ];
          };

          wiki-gui = folio-desktop;
        }
      );

      formatter = eachSystem (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
