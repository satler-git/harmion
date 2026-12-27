{ pkgs, lib, ... }:
{
  baseConfig = "0.16";

  # The CLI embeds its own license file, which sits outside the crate directory.
  crates.harmion = {
    src = lib.fileset.toSource {
      root = ./.;
      fileset = lib.fileset.unions [
        ./apps/cli
        ./licenses/harmion
      ];
    };
    workspaceMember = "apps/cli";
  };

  # Folio embeds both its license file and the fonts configured at build time.
  crates.harmion-wiki-gui = {
    src = lib.fileset.toSource {
      root = ./.;
      fileset = lib.fileset.unions [
        ./apps/wiki-gui
        ./licenses/wiki-gui
      ];
    };
    workspaceMember = "apps/wiki-gui";
    buildInputs = [
      pkgs.libxkbcommon
      pkgs.libxcb
    ];
    env = {
      WIKI_SANS_FONT = "${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-Regular.otf";
      WIKI_SANS_SEMIBOLD_FONT = "${pkgs.ibm-plex.sans-jp}/share/fonts/opentype/IBMPlexSansJP-SemiBold.otf";
      WIKI_MONO_FONT = "${pkgs.monaspace}/share/fonts/opentype/MonaspaceArgon-Regular.otf";
    };
  };

  crates.wayland-sys = {
    nativeBuildInputs = [ pkgs.pkg-config ];
    buildInputs = [ pkgs.wayland ];
  };

  crates.yeslogic-fontconfig-sys = {
    nativeBuildInputs = [ pkgs.pkg-config ];
    buildInputs = [ pkgs.fontconfig ];
  };

  crates.xkbcommon = {
    buildInputs = [
      pkgs.libxkbcommon
      pkgs.libxcb
    ];
  };

  crates.mote-hud.buildInputs = [
    pkgs.libxkbcommon
    pkgs.libxcb
  ];
}
