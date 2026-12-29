{
  stdenv,
  fetchurl,
  buildNpmPackage,
  libsecret,
  pkg-config,
  makeWrapper,
  electron-bin,
  electron,
  linux-wallpaperengine,
  ffmpeg,
  steamcmd,
  vips,
  walltone-native,
  lib,
}:

let
  electronCache =
    { electronBin }:
    stdenv.mkDerivation {
      pname = "electron-cache";
      inherit (electronBin) version src;
      dontUnpack = true;
      installPhase =
        let
          zipName = baseNameOf electronBin.src.url;
        in
        ''
          mkdir -p $out
          cp -r $src $out/${zipName}
        '';
    };
in
buildNpmPackage rec {
  pname = "walltone";
  version = "unstable-2025-08-08";

  # Without the Rust side, which is a package of its own.
  src = lib.fileset.toSource {
    root = ../../.;
    fileset = lib.fileset.difference ../../. (
      lib.fileset.unions [
        ../../Cargo.toml
        ../../Cargo.lock
        ../../packaging
        ../../walltone-app
        ../../walltone-protocol
        ../../walltone-runtime
      ]
    );
  };

  npmDepsHash = "sha256-dryMm7BhFtFVsYZ9bI5uiwyrxvXfNcLDwx59zjRE24s=";

  dontNpmBuild = true;
  makeCacheWritable = true;

  env = {
    ELECTRON_SKIP_BINARY_DOWNLOAD = 1;
    ELECTRON_FORGE_ELECTRON_ZIP_DIR = electronCache {
      electronBin = electron-bin.overrideAttrs (oldAttrs: {
        src = fetchurl {
          url = "https://github.com/electron/electron/releases/download/v37.2.5/electron-v37.2.5-linux-x64.zip";
          sha256 = "sha256-j7ueBRML3mDbl6BcB5aQOag+etuYhSUfkHJ60eBoS+c=";
        };
        version = "37.2.5";
      });
    };
  };

  buildInputs = [
    libsecret
    vips
  ];

  nativeBuildInputs = [
    pkg-config
    makeWrapper
  ];

  postBuild = ''
    npm run package
  '';

  postInstall = ''
    makeWrapper ${lib.getExe electron} $out/bin/${pname} \
      --set-default NODE_ENV production \
      --set-default WALLTONE_RUNTIME_BIN ${lib.getExe' walltone-native "walltone-runtime"} \
      --add-flags $out/lib/node_modules/${pname}/.vite/build/main.js \
      --prefix PATH : ${
        lib.makeBinPath [
          linux-wallpaperengine
          ffmpeg
          steamcmd
        ]
      }

    install -Dm644 walltone.desktop $out/share/applications/walltone.desktop
    install -Dm644 assets/icon.png $out/share/pixmaps/walltone.png
  '';
}
