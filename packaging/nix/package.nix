# The app and the wallpaper daemon.
{
  lib,
  stdenv,
  rustPlatform,
  makeWrapper,
  pkg-config,
  alsa-lib,
  aws-lc,
  ffmpeg,
  fontconfig,
  libGL,
  libx11,
  libxcb,
  libxcursor,
  libxi,
  libxkbcommon,
  libxrandr,
  vulkan-loader,
  wayland,
}:

let
  inherit (stdenv.hostPlatform) isLinux;

  # Opened at run time, so nothing records that they are needed.
  opened = [
    libGL
    libxkbcommon
    vulkan-loader
    wayland
    libx11
    libxcursor
    libxi
    libxrandr
    libxcb
  ];
in
rustPlatform.buildRustPackage {
  pname = "walltone";
  version = "0.1.0";

  src = lib.fileset.toSource {
    root = ../../.;
    fileset = lib.fileset.unions [
      ../../Cargo.toml
      ../../Cargo.lock
      ../../assets/icon.png
      ../../assets/icon.svg
      ../../walltone-app/Cargo.toml
      ../../walltone-app/build.rs
      ../../walltone-app/assets
      ../../walltone-app/src
      ../../walltone-app/walltone-app.desktop
      ../../walltone-protocol/Cargo.toml
      ../../walltone-protocol/src
      ../../walltone-runtime/Cargo.toml
      ../../walltone-runtime/build.rs
      ../../walltone-runtime/src
      ../../walltone-scene/Cargo.toml
      ../../walltone-scene/src
    ];
  };

  cargoLock.lockFile = ../../Cargo.lock;

  nativeBuildInputs = [
    makeWrapper
    pkg-config
    rustPlatform.bindgenHook
  ];

  buildInputs = [
    aws-lc
    ffmpeg
  ]
  ++ lib.optionals isLinux [
    alsa-lib
    wayland
  ];

  postInstall = lib.optionalString isLinux ''
    install -Dm644 walltone-app/walltone-app.desktop -t $out/share/applications
    install -Dm644 assets/icon.png $out/share/pixmaps/walltone.png
    install -Dm644 -t $out/share/licenses/walltone walltone-scene/src/shader/LICENSE-MIT
    install -Dm644 assets/icon.svg $out/share/icons/hicolor/scalable/apps/walltone.svg
  '';

  # A search path in the programs, and not LD_LIBRARY_PATH, which would also
  # reach the hooks and programs that they start.
  postFixup = lib.optionalString isLinux ''
    for program in walltone-app walltone-runtime; do
      patchelf --add-rpath ${lib.makeLibraryPath opened} $out/bin/$program
    done
    wrapProgram $out/bin/walltone-app \
      --set-default WALLTONE_LAUNCHER walltone-app \
      --suffix PATH : ${lib.makeBinPath [ fontconfig ]}
  '';

  meta = {
    description = "Wallpaper and theme manager, with its wallpaper daemon";
    homepage = "https://github.com/Kasper24/walltone";
    license = with lib.licenses; [
      gpl3Only
      mit
    ];
    mainProgram = "walltone-app";
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  };
}
