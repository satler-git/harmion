{
  description = "Harmion — local-first personal data cluster (native node, daemon, CLI)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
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
      crane,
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
            export LD_LIBRARY_PATH="${
              pkgs.lib.makeLibraryPath [
                pkgs.wayland
                pkgs.vulkan-loader
                pkgs.libglvnd
                pkgs.mesa
              ]
            }''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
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
          workspaceVersion = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
          fenixPkgs = fenix.packages.${system};
          rust = fenixPkgs.combine [
            (fenixPkgs.stable.withComponents [
              "cargo"
              "rustc"
            ])
          ];
          craneLib = (crane.mkLib pkgs).overrideToolchain rust;

          hudFonts = pkgs.symlinkJoin {
            name = "mote-hud-fonts";
            paths = [
              pkgs.ibm-plex
              pkgs.jetbrains-mono
              pkgs.noto-fonts-cjk-sans
            ];
          };
          outputHashes = {
            "git+https://github.com/bea4dev/AntiWebUI?rev=6908e3119db4ecf7080f57de59870e083f2cbc98#6908e3119db4ecf7080f57de59870e083f2cbc98" =
              "sha256-PLR9jCkBfWKA69L4qtDE1qFHkVPU1UgFRk9OC3Oqsqo=";
            "git+https://github.com/cbarrete/tree-sitter-ledger?rev=d5f3973cfe2d42f98819336ce6334ada75b7696f#d5f3973cfe2d42f98819336ce6334ada75b7696f" =
              "sha256-+BgSLNGbtRsQZkw4gBe2K2pcGynDDv8bh9upN3lDPAg=";
          };

          rootCargo = builtins.fromTOML (builtins.readFile ./Cargo.toml);
          expandMember =
            pattern:
            if lib.hasSuffix "/*" pattern then
              let
                dir = lib.removeSuffix "/*" pattern;
                entries = builtins.readDir (./. + "/${dir}");
              in
              map (name: "${dir}/${name}") (
                lib.filter (
                  name: entries.${name} == "directory" && builtins.pathExists (./. + "/${dir}/${name}/Cargo.toml")
                ) (builtins.attrNames entries)
              )
            else
              [ pattern ];
          workspaceMembers = lib.filter (
            member: !(builtins.elem member (rootCargo.workspace.exclude or [ ]))
          ) (lib.concatMap expandMember rootCargo.workspace.members);
          workspaceDependencies = rootCargo.workspace.dependencies or { };
          memberManifest = member: builtins.fromTOML (builtins.readFile (./. + "/${member}/Cargo.toml"));
          memberPackageName = member: (memberManifest member).package.name;
          packageToMember = lib.listToAttrs (
            map (member: lib.nameValuePair (memberPackageName member) member) workspaceMembers
          );

          normalizePath =
            path:
            let
              step =
                acc: part:
                if part == "" || part == "." then
                  acc
                else if part == ".." then
                  lib.init acc
                else
                  acc ++ [ part ];
            in
            lib.concatStringsSep "/" (lib.foldl' step [ ] (lib.splitString "/" path));

          dependencyTables =
            manifest:
            [
              (manifest.dependencies or { })
              (manifest.build-dependencies or { })
            ]
            ++ lib.concatMap (cfg: [
              (cfg.dependencies or { })
              (cfg.build-dependencies or { })
            ]) (lib.attrValues (manifest.target or { }));

          dependencyEntries =
            manifest:
            lib.concatMap (table: lib.mapAttrsToList (key: spec: { inherit key spec; }) table) (
              dependencyTables manifest
            );

          resolveDependency =
            member: entry:
            let
              spec = entry.spec;
              workspaceSpec = workspaceDependencies.${entry.key} or null;
            in
            if lib.isAttrs spec && (spec.workspace or false) then
              (
                if lib.isAttrs workspaceSpec && workspaceSpec ? path then normalizePath workspaceSpec.path else null
              )
            else if lib.isAttrs spec && spec ? path then
              normalizePath (member + "/" + spec.path)
            else if lib.isAttrs spec && spec ? package then
              packageToMember.${spec.package} or null
            else
              packageToMember.${entry.key} or null;

          closureOf =
            member:
            let
              direct = lib.filter (path: path != null) (
                map (resolveDependency member) (dependencyEntries (memberManifest member))
              );
            in
            lib.unique ([ member ] ++ lib.concatMap closureOf direct);

          patchPaths = lib.unique (
            lib.concatMap (
              section:
              lib.concatMap (
                entry: if lib.isAttrs entry && entry ? path then [ (normalizePath entry.path) ] else [ ]
              ) (lib.attrValues section)
            ) (lib.attrValues (rootCargo.patch or { }))
          );

          # Each package only receives its own workspace dependency closure,
          # the root manifests, and paths referenced by [patch]. Changes to an
          # unrelated app or crate no longer invalidate this package's source.
          packageSource =
            package: extraPaths:
            let
              member = packageToMember.${package};
              dirs = lib.unique (closureOf member ++ patchPaths ++ extraPaths);
              actualSource = lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions (
                  [
                    ./Cargo.toml
                    ./Cargo.lock
                  ]
                  ++ map (dir: ./. + "/${dir}") dirs
                );
              };
            in
            # Keep the other workspace members as manifest-only stubs so Cargo
            # still resolves the full workspace and the lock file stays valid
            # with --locked, while their source edits do not invalidate this
            # package.
            pkgs.runCommand "source" { } ''
              cp -a ${baseDummySrc}/. $out
              chmod -R u+w $out
              ${lib.concatMapStrings (dir: "rm -rf $out/${lib.escapeShellArg dir}\n") dirs}
              cp -a ${actualSource}/. $out/
              chmod -R u+w $out
            '';

          symlinkVendorDir = craneLib.vendorCargoDeps {
            cargoLock = ./Cargo.lock;
            inherit outputHashes;
          };
          # Crane vendors crates as symlinks to per-crate store paths. Some
          # crates compute a path across `..` from the source file path
          # (uniffi_bindgen resolves askama.toml this way), which breaks when a
          # symlink sits in the middle. Dereference the vendor tree once.
          cargoVendorDir = pkgs.runCommand "vendor-cargo-deps" { } ''
            mkdir -p $out
            cp -rL ${symlinkVendorDir}/. $out/
            chmod -R u+w $out
            sed -i "s|${symlinkVendorDir}|$out|g" $out/config.toml
          '';

          commonArgs = {
            inherit cargoVendorDir;
            strictDeps = true;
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
            WIKI_SANS_FONT = "${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-Regular.otf";
            WIKI_SANS_SEMIBOLD_FONT = "${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-SemiBold.otf";
            WIKI_MONO_FONT = "${pkgs.monaspace}/share/fonts/opentype/MonaspaceArgon-Regular.otf";
          };

          # Dummy out the workspace crates so dependency artifacts survive
          # source edits, but keep real local [patch] crates (third_party):
          # external crates from the same patched repository depend on their
          # public APIs.
          baseDummySrc = craneLib.mkDummySrc { src = ./.; };
          patchSource = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions (map (dir: ./. + "/${dir}") patchPaths);
          };
          dummySrc = pkgs.runCommand "source" { } ''
            cp -a ${baseDummySrc}/. $out
            chmod -R u+w $out
            ${lib.concatMapStrings (dir: "rm -rf $out/${lib.escapeShellArg dir}\n") patchPaths}
            cp -a ${patchSource}/. $out/
            chmod -R u+w $out
          '';
          cargoArtifacts = craneLib.buildDepsOnly (
            commonArgs
            // {
              inherit dummySrc;
              pname = "harmion-deps";
              version = workspaceVersion;
              doCheck = false;
            }
          );

          mkHarmion =
            {
              pname,
              package,
              bins,
              extraInstall ? "",
              extraSourcePaths ? [ ],
              extraAttrs ? { },
            }:
            craneLib.buildPackage (
              commonArgs
              // {
                inherit pname;
                version = workspaceVersion;
                src = packageSource package extraSourcePaths;
                inherit cargoArtifacts;
                cargoExtraArgs = "--locked --package ${package}";
                doCheck = false;
                postInstall = ''
                  ${lib.concatMapStrings (bin: ''
                    test -x "$out/bin/${bin}" || { echo "missing target binary: ${bin}" >&2; exit 1; }
                  '') bins}
                  ${extraInstall}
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
            extraSourcePaths = [ "licenses/harmion" ];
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
            extraInstall = ''
              wrapProgram $out/bin/mote-hud \
                --prefix PATH : ${
                  pkgs.lib.makeBinPath [
                    pkgs.wl-clipboard
                    pkgs.imagemagick
                  ]
                } \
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
            extraSourcePaths = [ "licenses/wiki-gui" ];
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
