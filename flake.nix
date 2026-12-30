{
  description = "Omni Music — local-first desktop & LAN music hub (Tauri v2, Svelte 5, Rust DSP, GAP v2.2.0)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      supportedSystems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = nixpkgs.lib.genAttrs supportedSystems;
    in {
      devShells = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          runtimeLibs = with pkgs; [
            webkitgtk_4_1
            gtk3
            libayatana-appindicator
            librsvg
            xdotool
            alsa-lib
            dbus
            openssl
            glib
            cairo
            pango
            gdk-pixbuf
            harfbuzz
            libsoup_3
            gst_all_1.gstreamer
            gst_all_1.gst-plugins-base
            gst_all_1.gst-plugins-good
            glib-networking
          ];
        in {
          default = pkgs.mkShell {
            packages = with pkgs; [
              pkg-config
              gcc
              gnumake
              cmake
              nodejs_22
              ffmpeg
              yt-dlp
              cargo
              rustc
              clippy
              rustfmt
            ] ++ runtimeLibs;

            PKG_CONFIG_PATH = nixpkgs.lib.makeSearchPathOutput "dev" "lib/pkgconfig" runtimeLibs;
            LD_LIBRARY_PATH = nixpkgs.lib.makeLibraryPath runtimeLibs;
            GIO_MODULE_DIR = "${pkgs.glib-networking}/lib/gio/modules";
            XDG_DATA_DIRS = "${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}";
            OMNI_DISABLE_KEYCHAIN = "1";

            shellHook = ''
              echo "Omni Music NixOS devShell ready (Node $(node -v), Rust $(rustc --version | cut -d' ' -f2))."
              echo "Note: vendored GAP crates require rustc >= 1.98.1."
              echo "Wayland/NVIDIA hint: if WebKit renders blank, run WEBKIT_DISABLE_DMABUF_RENDERER=1 npm run tauri dev"
            '';
          };
        });
    };
}
